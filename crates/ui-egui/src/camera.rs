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
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;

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
    /// The editor's greyscale texture of the latest frame, keyed by the frame sequence.
    gray: Option<(u64, TextureHandle)>,
    /// The context the last `tick` saw, for building the greyscale texture on demand.
    ctx: Option<egui::Context>,
    /// The Cameo Preview toggle in the Camera Format tab.
    preview: bool,
    /// The running show's identity and current slide, so a new show — or an explicit jump to a
    /// hidden slide — recomputes whether it has a cameo.
    show_instance: Option<(u64, usize)>,
    /// The running show contains at least one cameo, so the camera is live on it.
    show_wants: bool,
    /// The last value of `preview || show_wants` a start/stop acted on.
    wanted: bool,
    /// Editor overlays of the shapes stacked above live frames, one per slice so content between
    /// two live frames paints at its stack position: slide identity, texture size, skipped ids,
    /// grayscale, GIF frames, edited shape, texture, and whether the animation preview moved them.
    #[allow(clippy::type_complexity)]
    over: Vec<(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool)>,
    /// The master behind the cached overlays: a theme or colour edit changes only the master, so
    /// its pointer identity must invalidate the cache even when the slide `Arc` is unchanged.
    over_master: Option<usize>,
    /// The show demand last acted on, so a failed open is not retried for unchanged content.
    attempted: Option<(u64, usize, usize)>,
    /// The current show demand key: show, slide and a hash of the slide's camera content.
    demand: Option<(u64, usize, usize)>,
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
            gray: None,
            ctx: None,
            preview: false,
            show_instance: None,
            show_wants: false,
            wanted: false,
            over: vec![],
            over_master: None,
            attempted: None,
            // The unset demand key is a real value, distinct from the initial `attempted: None`,
            // so the first explicit preview toggle always reaches the backend.
            demand: Some((0, 0, 0)),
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

    /// Sequence of the most recent camera frame; `0` before the first frame.
    pub fn frame_seq(&self) -> u64 {
        self.frame.as_ref().map_or(0, |f| f.seq)
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref().map(|(_, t)| t)
    }

    /// The live frame's texture for the editor canvas: greyscale while the editor view is grey,
    /// the ordinary coloured texture for the slideshow. The frame sequence keys the cache.
    pub fn editor_texture(&mut self, gray: bool) -> Option<TextureHandle> {
        if !gray {
            return self.texture.as_ref().map(|(_, t)| t.clone());
        }
        let frame = self.frame.clone()?;
        let seq = frame.seq;
        if self.gray.as_ref().is_none_or(|(s, _)| *s != seq) {
            let mut image = color_image(&frame)?;
            for px in &mut image.pixels {
                let l = (0.299 * f32::from(px.r()) + 0.587 * f32::from(px.g()) + 0.114 * f32::from(px.b())).round() as u8;
                *px = Color32::from_rgba_premultiplied(l, l, l, px.a());
            }
            let ctx = self.ctx.as_ref()?;
            self.gray = Some(match self.gray.take() {
                Some((_, mut texture)) => {
                    texture.set(image, TextureOptions::LINEAR);
                    (seq, texture)
                }
                None => (seq, ctx.load_texture("cameo-preview-gray", image, TextureOptions::LINEAR)),
            });
        }
        self.gray.as_ref().map(|(_, t)| t.clone())
    }

    /// A sentence for a tooltip or the status bar.
    pub fn status_text(&self) -> String {
        match &self.status {
            CameraStatus::Off if !self.available() => "Camera capture is not available".into(),
            CameraStatus::Off => "Camera preview is off".into(),
            CameraStatus::Starting => "Opening the camera…".into(),
            CameraStatus::Live(info) => format!("Live camera {}x{} at {:.0} fps", info.width, info.height, info.fps),
            CameraStatus::Failed(error) => error_text(error),
        }
    }

    /// Turn the Cameo preview on or off. Turning it on is the only place a device is enumerated.
    pub fn set_preview(&mut self, on: bool) {
        if self.preview == on {
            if on {
                // An explicit preview request retries even when a previous open failed for
                // unchanged demand.
                self.attempted = None;
                self.refresh_want();
            }
            return;
        }
        self.preview = on;
        // A preview toggle is an explicit attempt: never treat the unset initial demand/attempted
        // pair as an attempt already made.
        self.attempted = None;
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
        // Recompute the demand even for the same (show, slide): a control client can insert or
        // remove a Cameo without navigating, and the camera must follow the slide's content.
        self.show_instance = instance;
        let content = match (instance, doc) {
            (Some((_, slide)), Some(doc)) => doc.slides.get(slide).map_or(0, |s| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                s.shapes.len().hash(&mut h);
                for sh in &s.shapes {
                    sh.id.hash(&mut h);
                    sh.cameo.is_some().hash(&mut h);
                }
                h.finish() as usize
            }),
            _ => 0,
        };
        self.demand = Some(match instance {
            Some((uid, slide)) => (uid, slide, content),
            None => (0, 0, 0),
        });
        // Without a backend (the web, tests, `DECKCRAFT_NO_CAMERA`) a show that contains a Cameo
        // must not request capture: it would report Unsupported on every Cameo slide. An explicit
        // preview request still reports it, so the toggle stays honest.
        let wants = match (instance, doc) {
            (Some((_, slide)), Some(doc)) => doc.slides.get(slide).is_some_and(|s| !s.hidden && !cameo_boxes(&s.shapes).is_empty()),
            _ => false,
        };
        self.show_wants = wants && self.source.is_some();
        self.refresh_want();
    }

    /// Drain events and upload the newest frame. Returns a one-shot message for the status bar.
    /// Call once per logic pass; it never blocks.
    pub fn tick(&mut self, ctx: &egui::Context) -> Option<String> {
        self.ctx = Some(ctx.clone());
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
                        // The bounded queue may have been full when the worker failed: the reason
                        // is kept outside it so the status never degrades to a plain "off".
                        let terminal = session.terminal.lock().ok().and_then(|mut kept| kept.take());
                        if let Some(error) = terminal {
                            self.notice = Some(error_text(&error));
                            self.status = CameraStatus::Failed(error);
                        } else if !matches!(self.status, CameraStatus::Failed(_)) {
                            self.status = CameraStatus::Off;
                        }
                        ended = true;
                        break;
                    }
                }
            }
            if let Some(frame) = session.latest.lock().ok().and_then(|mut kept| kept.take()) {
                self.frame = Some(Arc::new(frame));
            }
        }
        if ended {
            self.session = None;
            self.frame = None;
            self.texture = None;
            self.gray = None;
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
        if want && self.attempted == self.demand && (self.wanted || matches!(self.status, CameraStatus::Failed(_))) {
            // A failed open is not retried for unchanged show demand; an off-to-on demand change
            // (hiding then unhiding the slide) has no failure and must restart capture.
            return;
        }
        if want == self.wanted {
            self.attempted = self.demand;
            return;
        }
        self.wanted = want;
        self.attempted = self.demand;
        if want { self.start() } else { self.stop() }
    }

    fn start(&mut self) {
        self.frame = None;
        self.texture = None;
        self.gray = None;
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
        self.gray = None;
    }

    fn upload(&mut self, ctx: &egui::Context, frame: &CameraFrame) {
        let Some(image) = color_image(frame) else { return };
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
    let pixels = frame.rgba[..bytes].as_chunks::<4>().0.iter().map(|c| Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])).collect();
    Some(ColorImage::new([width, height], pixels))
}

/// True while a screenshot is queued or being read back: the captured frame excludes live camera
/// layers even though the on-screen frame shows them.
pub(crate) fn capture_hides_live(app: &SlideApp) -> bool {
    app.control.as_ref().is_some_and(|c| c.captures.any_unissued() || c.captures.any_pending())
}

/// Whether a unit reveal rectangle leaves no area to paint.
fn clip_is_empty(clip: [f64; 4]) -> bool {
    !(clip[0] < clip[2] && clip[1] < clip[3])
}

/// One Cameo's animation state at time `t` on the play-everything clock, with its enclosing
/// groups' opacity and reveal clips folded into the Cameo's own state (`None` when the Cameo or
/// an ancestor is hidden or faded out). The clip is in the Cameo's local unit box, so an empty
/// effective rectangle means the renderer paints no layer.
fn cameo_state_at(cameo: &CameoBox<'_>, tl: &deckcraft_anim::Timeline, t: f64) -> Option<ShapeState> {
    let x = cameo.xfrm;
    let mut state = crate::canvas::preview::shape_state_at(tl, cameo.shape.id, t);
    let c = Point::new(x.w / 2.0, x.h / 2.0);
    let around = deckcraft_geom::Affine::translate(c.to_vec2())
        * deckcraft_geom::Affine::rotate(state.rotate.to_radians())
        * deckcraft_geom::Affine::scale_non_uniform(state.scale.0, state.scale.1)
        * deckcraft_geom::Affine::translate(-c.to_vec2());
    let inv_cameo = around.inverse() * x.affine().inverse() * deckcraft_geom::Affine::translate(-state.offset) * cameo.parent.inverse();
    let mut prefix = deckcraft_geom::Affine::IDENTITY;
    let mut inherited_clip: Option<[f64; 4]> = None;
    for (ancestor, group_xfrm, child_map) in &cameo.groups {
        let group = crate::canvas::preview::shape_state_at(tl, *ancestor, t);
        if !group.visible || group.opacity <= 0.0 {
            return None;
        }
        state.opacity *= group.opacity;
        if let Some(c) = group.clip {
            // Map the group's reveal rectangle from group-local box coordinates into the Cameo's
            // local box and intersect; axis-aligned reveals stay exact, rotated reveals use the
            // conservative local bounding box.
            let (gw, gh) = (group_xfrm.w, group_xfrm.h);
            let to_cameo = inv_cameo * prefix * group_xfrm.affine();
            let mut lo = (f64::INFINITY, f64::INFINITY);
            let mut hi = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            for (u, v) in [(c[0] * gw, c[1] * gh), (c[2] * gw, c[1] * gh), (c[2] * gw, c[3] * gh), (c[0] * gw, c[3] * gh)] {
                let q = to_cameo * deckcraft_geom::Point::new(u, v);
                lo.0 = lo.0.min(q.x);
                lo.1 = lo.1.min(q.y);
                hi.0 = hi.0.max(q.x);
                hi.1 = hi.1.max(q.y);
            }
            let fx0 = (lo.0 / x.w).clamp(0.0, 1.0);
            let fy0 = (lo.1 / x.h).clamp(0.0, 1.0);
            let fx1 = (hi.0 / x.w).clamp(0.0, 1.0);
            let fy1 = (hi.1 / x.h).clamp(0.0, 1.0);
            let cur = inherited_clip.unwrap_or([0.0, 0.0, 1.0, 1.0]);
            inherited_clip = Some([cur[0].max(fx0), cur[1].max(fy0), cur[2].min(fx1), cur[3].min(fy1)]);
        }
        prefix *= *child_map;
    }
    if let Some(c) = inherited_clip {
        state.clip = Some(match state.clip {
            Some(own) => [own[0].max(c[0]), own[1].max(c[1]), own[2].min(c[2]), own[3].min(c[3])],
            None => c,
        });
    }
    (state.visible && state.opacity > 0.0).then_some(state)
}

/// One Cameo's animation state and shape-local→slide affine at the preview time, or `None` when
/// the preview hides it or clips it empty. The live skip list and the painted layer both start
/// from this one result, so a Cameo is skipped only when its layer is painted.
fn cameo_layer(cameo: &CameoBox<'_>, frame: Option<(&deckcraft_anim::Timeline, f64)>) -> Option<(Option<ShapeState>, deckcraft_geom::Affine)> {
    let (x, parent) = (cameo.xfrm, cameo.parent);
    let st = match frame {
        Some((tl, t)) => Some(cameo_state_at(cameo, tl, t).filter(|st| !st.clip.is_some_and(clip_is_empty))?),
        None => None,
    };
    let m = match st.as_ref() {
        Some(s) => {
            // Shape-local animation first, then the shape's own box, then the slide-space offset:
            // the renderer composes `translate(offset) * shape * around`.
            let centre = Point::new(x.w / 2.0, x.h / 2.0);
            let around = deckcraft_geom::Affine::translate(centre.to_vec2())
                * deckcraft_geom::Affine::rotate(s.rotate.to_radians())
                * deckcraft_geom::Affine::scale_non_uniform(s.scale.0, s.scale.1)
                * deckcraft_geom::Affine::translate(-centre.to_vec2());
            parent * deckcraft_geom::Affine::translate(s.offset) * x.affine() * around
        }
        // No animation: the shape's own box (translation, rotation, flips) still maps the
        // shape-local mesh into slide space, exactly once.
        None => parent * x.affine(),
    };
    Some((st, m))
}

/// Whether a Cameo is drawn as a live camera frame: its box must have a drawable area, and it
/// must not be hidden, faded away or clipped empty by the animation preview. The live layer list
/// and the painting must agree: a shape the base render skips must also be painted, or it
/// disappears from the canvas.
fn cameo_is_live(cameo: &CameoBox<'_>, frame: Option<(&deckcraft_anim::Timeline, f64)>) -> bool {
    if live_alpha(cameo.shape) <= 0.0 || !drawable_size(cameo.xfrm.w, cameo.xfrm.h) {
        return false;
    }
    let Some((st, m)) = cameo_layer(cameo, frame) else { return false };
    // Painting must agree with eligibility: a crop that leaves the Camera Shape with no picture,
    // or an animation whose scale collapses the outline to a line, produces an empty mesh, so the
    // Cameo is not a live layer and must not suppress shapes above it. Compute the mesh the
    // painter would, with the same animated affine.
    let fills = cameo_fills(cameo.shape, cameo.xfrm.w, cameo.xfrm.h);
    if fills.iter().all(|fill| fill.contours.is_empty()) {
        return false;
    }
    let crop = match &cameo.shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.crop,
        _ => [0.0; 4],
    };
    let opacity = st.as_ref().map_or(1.0, |s| s.opacity) * live_alpha(cameo.shape);
    let tint = Color32::from_white_alpha((opacity * 255.0).round().clamp(0.0, 255.0) as u8);
    let reveal = st.as_ref().and_then(|s| s.clip);
    let mesh = cameo_mesh(&fills, cameo.xfrm, crop, egui::TextureId::User(0), [1, 1], tint, reveal, &|p| {
        let q = m * p;
        pos2(q.x as f32, q.y as f32)
    });
    !mesh.is_empty()
}

/// The live frame of every Cameo on editor slide `slide`, in slide order, in screen space
/// through `view`; the caller interleaves them with video frames by stack position and appends
/// the returned overlay last. Empty while the preview is off or the camera has no frame yet.
/// The Cameos in the current selection, in selection order: the Camera Format commands resolve
/// their targets when they run, so a saved toolbar button never carries an earlier selection.
pub(crate) fn selected_cameo_ids(app: &SlideApp) -> Vec<u32> {
    app.session.active().map(|st| st.selected_shapes().iter().filter(|s| s.is_cameo()).map(|s| s.id.0).collect()).unwrap_or_default()
}

/// The frame's dimensions when it has a drawable, renderer-handleable RGBA image.
fn frame_dims(frame: &CameraFrame) -> Option<(u32, u32)> {
    let (w, h) = (frame.width, frame.height);
    let bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    (w > 0 && h > 0 && w <= u32::from(u16::MAX) && h <= u32::from(u16::MAX) && frame.rgba.len() >= bytes).then_some((w, h))
}

/// Whether the host has a frame the renderer can paint inside a fading group.
fn camera_frame_ready(host: &CameraHost) -> bool {
    host.texture().is_some() && host.frame().is_some_and(|f| frame_dims(f).is_some())
}

/// The latest camera frame as straight RGBA8 for `paint::picture_frame`.
pub(crate) fn frame_image(host: &CameraHost) -> Option<deckcraft_render::Image> {
    let frame = host.frame()?;
    let (w, h) = frame_dims(frame)?;
    let bytes = w as usize * h as usize * 4;
    Some(deckcraft_render::Image { width: w, height: h, pixels: frame.rgba[..bytes].to_vec() })
}

/// Whether an enclosing group is mid-fade on the animation preview. Painting the group's static
/// children and this Cameo separately would apply the group's opacity twice and expose lower
/// content, so such a Cameo renders inside the group's own renderer layer instead.
fn cameo_in_fading_group(cameo: &CameoBox<'_>, tl: &deckcraft_anim::Timeline, t: f64) -> bool {
    cameo.groups.iter().any(|(ancestor, _, _)| {
        let st = crate::canvas::preview::shape_state_at(tl, *ancestor, t);
        st.visible && st.opacity < 0.999
    })
}

/// Live Cameos inside a fading ancestor group, which the renderer paints from the camera frame
/// so the group's opacity composites them together with the group's static children.
pub(crate) fn baked_cameo_ids(app: &mut SlideApp) -> Vec<ShapeId> {
    if capture_hides_live(app) || !app.camera.preview_on() || !camera_frame_ready(&app.camera) {
        return Vec::new();
    }
    let Some((tl, t)) = app.anim_preview_draw() else { return Vec::new() };
    let Some(d) = app.session.active() else { return Vec::new() };
    if d.selection.target != deckcraft_engine::Target::Slides {
        return Vec::new();
    }
    let Some(slide) = d.doc.slides.get(d.selection.slide) else { return Vec::new() };
    cameo_boxes(&slide.shapes)
        .into_iter()
        .filter(|b| cameo_in_fading_group(b, &tl, t) && cameo_is_live(b, Some((&tl, t))))
        .map(|b| b.shape.id)
        .collect()
}

/// Cameo shapes whose live camera frame is currently available for the active editor slide; the
/// base render skips their placeholder so it cannot show through a translucent live frame.
pub(crate) fn live_cameo_ids(app: &mut SlideApp) -> Vec<ShapeId> {
    if capture_hides_live(app) || !app.camera.preview_on() || !camera_frame_ready(&app.camera) {
        return Vec::new();
    }
    // Match preview_layers: Cameos hidden/faded, or clipped by an empty reveal, by the animation
    // preview are not painted, so the base render must keep their placeholders and upper content.
    let frame = app.anim_preview_draw();
    let Some(d) = app.session.active() else { return Vec::new() };
    if d.selection.target != deckcraft_engine::Target::Slides {
        return Vec::new();
    }
    let Some(slide) = d.doc.slides.get(d.selection.slide) else { return Vec::new() };
    cameo_boxes(&slide.shapes)
        .into_iter()
        .filter(|b| cameo_is_live(b, frame.as_ref().map(|(tl, t)| (tl, *t))))
        .filter(|b| !frame.as_ref().is_some_and(|(tl, t)| cameo_in_fading_group(b, tl, *t)))
        .map(|c| c.shape.id)
        .collect()
}

pub(crate) fn preview_layers(app: &mut SlideApp, view: &craft::behavior::CanvasView) -> Vec<(ShapeId, Vec<egui::Shape>)> {
    // A screenshot captures the window as painted: never paint the live camera into it, or the
    // presenter's image would be written wherever the screenshot is saved or sent.
    if capture_hides_live(app) {
        app.camera.over.clear();
        return vec![];
    }
    if !app.camera.preview_on() {
        app.camera.over.clear();
        return vec![];
    }
    let gray = app.ui.grayscale;
    let Some(texture) = app.camera.editor_texture(gray) else { return vec![] };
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
    for cameo in cameo_boxes(&slide.shapes) {
        // A Cameo inside a fading group is drawn by the slide render with the camera frame, so
        // the group's children composite before its opacity applies.
        if let Some((tl, t)) = frame.as_ref()
            && cameo_in_fading_group(&cameo, tl, *t)
        {
            continue;
        }
        let shape = cameo.shape;
        // A preview that hides or fades the Cameo out paints nothing: the unanimated fallback
        // belongs to a slide without a preview, not to a Cameo the preview hides.
        let Some((st, m)) = cameo_layer(&cameo, frame.as_ref().map(|(tl, t)| (tl, *t))) else { continue };
        let opacity = st.as_ref().map_or(1.0, |s| s.opacity);
        let to_screen = |p: Point| {
            let q = m * p;
            view.to_screen(kurbo::Point::new(q.x, q.y))
        };
        let shapes = cameo_shapes(&texture, shape, cameo.xfrm, opacity, st.as_ref().and_then(|s| s.clip), &to_screen);
        if !shapes.is_empty() {
            layers.push((shape.id, shapes));
        }
    }
    let _ = (ptr, editing);
    layers
}

/// The overlay texture for the shapes stacked above `live` (a prefix of the slide's live layers,
/// in paint order), rendered once per skip list and cached. `None` when nothing is above them.
pub(crate) fn overlay_for(app: &mut SlideApp, view: &craft::behavior::CanvasView, ctx: &egui::Context, live: &[ShapeId]) -> Option<TextureHandle> {
    overlay_for_band(app, view, ctx, live, &[])
}

/// Overlay for an intermediate live prefix, limited to the band below the next live layer.
pub(crate) fn overlay_for_band(
    app: &mut SlideApp,
    view: &craft::behavior::CanvasView,
    ctx: &egui::Context,
    live: &[ShapeId],
    upper: &[ShapeId],
) -> Option<TextureHandle> {
    let (doc, idx, ptr, editing) = match app.session.active() {
        Some(d) if d.selection.target == deckcraft_engine::Target::Slides => {
            let ptr = d.doc.slides.get(d.selection.slide).map(|s| std::sync::Arc::as_ptr(s) as usize);
            let editing = d.selection.text.as_ref().filter(|t| !t.notes).map(|t| t.shape);
            (d.doc.clone(), d.selection.slide, ptr, editing)
        }
        _ => return None,
    };
    let ptr = ptr?;
    overlay_texture(app, view, &doc, idx, ptr, editing, ctx, live, upper)
}

/// The editor overlay of the shapes stacked above `live`, at the slide texture's pixel size so it
/// lands texel-aligned, cached on the slide identity, size and skip list (re-rendered while the
/// animation preview moves shapes).
#[allow(clippy::too_many_arguments)] // the slice needs the doc/slide identity, cache key and source context
fn overlay_texture(
    app: &mut SlideApp,
    view: &craft::behavior::CanvasView,
    doc: &Presentation,
    idx: usize,
    ptr: usize,
    editing: Option<ShapeId>,
    ctx: &egui::Context,
    live: &[ShapeId],
    upper: &[ShapeId],
) -> Option<TextureHandle> {
    let skip = crate::show::render::between_live(doc, idx, live, upper);
    if skip.is_empty() {
        return None;
    }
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
    let master = doc
        .slides
        .get(idx)
        .and_then(|sl| doc.master_for(sl))
        .and_then(|(m, _)| doc.masters.iter().find(|x| std::ptr::eq(x.as_ref(), m)).map(|x| std::sync::Arc::as_ptr(x) as usize))
        .unwrap_or(0);
    if app.camera.over_master != Some(master) {
        app.camera.over.clear();
        app.camera.over_master = Some(master);
    }
    let slot = |o: &(usize, (u32, u32), Vec<ShapeId>, bool, u64, Option<ShapeId>, TextureHandle, bool)| {
        o.0 == ptr && o.1 == size && o.2 == skip && o.3 == gray && o.4 == gkey && o.5 == editing
    };
    let pos = app.camera.over.iter().position(slot);
    let fresh = pos.is_some_and(|p| app.camera.over[p].7 == animated);
    if !fresh || animated {
        let frame = app.anim_preview_draw();
        let state_of = |id: ShapeId| frame.as_ref().map(|(tl, t)| crate::canvas::preview::shape_state_at(tl, id, *t)).unwrap_or_default();
        let state: Option<&dyn Fn(ShapeId) -> deckcraft_render::ShapeState> = Some(&state_of);
        let baked = baked_cameo_ids(app);
        let camera_image = if baked.is_empty() { None } else { frame_image(&app.camera) };
        let camera_frames: Vec<(ShapeId, &deckcraft_render::Image)> = match &camera_image {
            Some(img) => baked.iter().map(|id| (*id, img)).collect(),
            None => Vec::new(),
        };
        let opts = deckcraft_render::RenderOpts {
            scale: size.0 as f64 / doc.slide_size.width.max(1.0),
            edit: true,
            size: Some(size),
            state,
            skip: &skip,
            editing_text: editing,
            gif_times: &times,
            threads: crate::show::render::render_threads(),
            camera_frames: &camera_frames,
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
                // A long edit would accrue one full-slide texture per live prefix; keep the
                // slices of this slide and size only.
                // Keep other live prefixes for this slide, but replace variants of this prefix
                // that were cached for an older GIF frame.
                // Only this slide's overlays are kept: an edited slide is a new allocation
                // (copy-on-write), so the previous ones would pile up for the whole session.
                app.camera.over.retain(|o| o.0 == ptr && o.1 == size && (o.2 != *skip || o.3 != gray || o.5 != editing || o.4 == gkey));
                let tex = crate::textures::upload_editor(ctx, "cameo-overlay", ci);
                app.camera.over.push((ptr, size, skip.clone(), gray, gkey, editing, tex, animated));
            }
        }
    }
    let pos = app.camera.over.iter().position(|o| o.0 == ptr && o.1 == size && o.2 == skip && o.3 == gray && o.4 == gkey && o.5 == editing)?;
    Some(app.camera.over[pos].6.clone())
}

/// Paint `texture` only where the live frames cover the slide: `meshes` are their Cameo meshes in
/// screen space, `rects` the live video frames. Outside them the base slide already draws the
/// same shapes; redrawing them here would darken translucent fills once more.
pub(crate) fn masked_overlay(texture: egui::TextureId, meshes: &[egui::Mesh], rects: &[Rect], slide_rect: Rect) -> Option<egui::Shape> {
    let uv = |pos: Pos2| {
        pos2(
            ((pos.x - slide_rect.min.x) / slide_rect.width().max(1e-4)).clamp(0.0, 1.0),
            ((pos.y - slide_rect.min.y) / slide_rect.height().max(1e-4)).clamp(0.0, 1.0),
        )
    };
    if meshes.is_empty() {
        // Video rectangles can overlap. Split the union into disjoint cells and add each covered
        // cell once, or a translucent band would be blended twice over the shared area.
        let mut mesh = Mesh::with_texture(texture);
        let mut xs: Vec<f32> = rects.iter().flat_map(|r| [r.min.x, r.max.x]).collect();
        let mut ys: Vec<f32> = rects.iter().flat_map(|r| [r.min.y, r.max.y]).collect();
        xs.sort_by(f32::total_cmp);
        xs.dedup();
        ys.sort_by(f32::total_cmp);
        ys.dedup();
        for wx in xs.windows(2) {
            for wy in ys.windows(2) {
                let cell = Rect::from_min_max(pos2(wx[0], wy[0]), pos2(wx[1], wy[1]));
                if cell.width() <= 0.0 || cell.height() <= 0.0 || !rects.iter().any(|r| r.contains(cell.center())) {
                    continue;
                }
                let base = mesh.vertices.len() as u32;
                for p in [cell.min, pos2(cell.max.x, cell.min.y), cell.max, pos2(cell.min.x, cell.max.y)] {
                    mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: uv(p), color: Color32::WHITE });
                }
                for i in [0, 1, 2, 0, 2, 3] {
                    mesh.indices.push(base + i);
                }
            }
        }
        return (!mesh.is_empty()).then(|| egui::Shape::mesh(mesh));
    }
    // Union every Cameo triangle and video rectangle into disjoint polygons, then triangulate the
    // union: overlapping live masks must cover the overlay once, not blend it twice.
    let mut polys: Vec<Vec<[f64; 2]>> = Vec::new();
    let ccw = |mut poly: Vec<[f64; 2]>| -> Vec<[f64; 2]> {
        if poly_area(&poly) < 0.0 {
            poly.reverse();
        }
        poly
    };
    for r in rects {
        polys.push(ccw(vec![
            [f64::from(r.min.x), f64::from(r.min.y)],
            [f64::from(r.max.x), f64::from(r.min.y)],
            [f64::from(r.max.x), f64::from(r.max.y)],
            [f64::from(r.min.x), f64::from(r.max.y)],
        ]));
    }
    for m in meshes {
        for tri in m.indices.as_chunks::<3>().0 {
            let mut poly = Vec::with_capacity(3);
            for &i in tri {
                let p = m.vertices[i as usize].pos;
                poly.push([f64::from(p.x), f64::from(p.y)]);
            }
            polys.push(ccw(poly));
        }
    }
    let first = polys.first().cloned()?;
    // Fold pairwise unions keeping i_overlay's Shape structure (outer contour + hole contours).
    let mut shapes: Vec<Vec<Vec<[f64; 2]>>> = vec![vec![first]];
    for poly in polys.into_iter().skip(1) {
        let clip = vec![vec![poly]];
        shapes = shapes.overlay(&clip, OverlayRule::Union, FillRule::NonZero);
    }
    let mut mesh = Mesh::with_texture(texture);
    for shape in &shapes {
        for tri in triangulate_shape(shape) {
            let base = mesh.vertices.len() as u32;
            for p in tri {
                let pos = pos2(p[0] as f32, p[1] as f32);
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: uv(pos), color: Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
    }
    (!mesh.is_empty()).then(|| egui::Shape::mesh(mesh))
}

fn poly_area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1]).sum::<f64>() / 2.0
}

/// Triangulate a shape (outer contour plus any hole contours) exactly: split at every vertex y and
/// fill each horizontal slab between sorted edge crossings under the even-odd rule. Holes stay
/// open and concave contours are handled without ear-clipping assumptions.
fn triangulate_shape(shape: &[Vec<[f64; 2]>]) -> Vec<[[f64; 2]; 3]> {
    if shape.is_empty() {
        return Vec::new();
    }
    let mut ys: Vec<f64> = shape.iter().flatten().filter(|p| p[0].is_finite() && p[1].is_finite()).map(|p| p[1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let mut out = Vec::new();
    for pair in ys.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        if y1 - y0 <= 1e-9 {
            continue;
        }
        let mid = (y0 + y1) * 0.5;
        let mut cross: Vec<(f64, f64, f64)> = Vec::new();
        for contour in shape {
            let n = contour.len();
            for i in 0..n {
                let (a, b) = (contour[i], contour[(i + 1) % n]);
                if (a[1] <= mid && b[1] > mid) || (b[1] <= mid && a[1] > mid) {
                    let x_at = |y: f64| a[0] + (b[0] - a[0]) * ((y - a[1]) / (b[1] - a[1]));
                    let xm = x_at(mid);
                    if xm.is_finite() {
                        cross.push((xm, x_at(y0), x_at(y1)));
                    }
                }
            }
        }
        cross.sort_by(|a, b| a.0.total_cmp(&b.0));
        for chunk in cross.as_chunks::<2>().0 {
            let (_, l0, l1) = chunk[0];
            let (_, r0, r1) = chunk[1];
            if (r0 - l0).abs() <= 1e-9 && (r1 - l1).abs() <= 1e-9 {
                continue;
            }
            let p00 = [l0, y0];
            let p10 = [r0, y0];
            let p11 = [r1, y1];
            let p01 = [l1, y1];
            out.push([p00, p10, p11]);
            out.push([p00, p11, p01]);
        }
    }
    out
}

/// Clip a shape-local contour to a unit reveal rectangle.
fn clip_contour(points: &[Point], w: f64, h: f64, clip: [f64; 4]) -> Vec<Point> {
    let (l, t, r, b) = (clip[0] * w, clip[1] * h, clip[2] * w, clip[3] * h);
    let mut poly = points.to_vec();
    for (value, side) in [(l, 0u8), (r, 1u8), (t, 2u8), (b, 3u8)] {
        if poly.is_empty() {
            break;
        }
        let inside = |p: &Point| match side {
            0 => p.x >= value,
            1 => p.x <= value,
            2 => p.y >= value,
            _ => p.y <= value,
        };
        let cross = |a: &Point, b: &Point| match side {
            0 | 1 => {
                let d = b.x - a.x;
                let q = if d.abs() < f64::EPSILON { 0.0 } else { (value - a.x) / d };
                Point::new(value, a.y + (b.y - a.y) * q)
            }
            _ => {
                let d = b.y - a.y;
                let q = if d.abs() < f64::EPSILON { 0.0 } else { (value - a.y) / d };
                Point::new(a.x + (b.x - a.x) * q, value)
            }
        };
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let cur = poly[i];
            let prev = poly[(i + poly.len() - 1) % poly.len()];
            match (inside(&prev), inside(&cur)) {
                (true, true) => out.push(cur),
                (true, false) => out.push(cross(&prev, &cur)),
                (false, true) => {
                    out.push(cross(&prev, &cur));
                    out.push(cur);
                }
                (false, false) => {}
            }
        }
        poly = out;
    }
    poly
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
    doc.slides.get(slide).map(|s| cameo_boxes(&s.shapes).into_iter().map(|b| b.shape.id).collect()).unwrap_or_default()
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

/// A Cameo's own box and the full affine of the groups enclosing it. `Xfrm` cannot represent the
/// skew a rotated child acquires inside a non-uniformly scaled group, so the live frame uses the
/// group affine exactly as the slide renderer does instead of a flattened `child_to_parent` box.
pub(crate) struct CameoBox<'a> {
    pub shape: &'a deckcraft_model::Shape,
    pub xfrm: deckcraft_geom::Xfrm,
    pub parent: deckcraft_geom::Affine,
    /// Per-ancestor local mapping: (group id, group-local box transform B, child mapping G).
    /// Animating a group is `translate(offset) * B * around * B^-1` in its parent space, then `G`
    /// maps into the group's child coordinate space.
    pub groups: Vec<(ShapeId, deckcraft_geom::Xfrm, deckcraft_geom::Affine)>,
}

/// Cameos on a slide, including Cameos inside groups, with the full affine chain down to the
/// slide. Hidden Cameos and Cameos inside a hidden group are skipped, matching the renderer: a
/// hidden Cameo must not paint its live frame in the editor or the show (see `placed::place`).
pub(crate) fn cameo_boxes(shapes: &[deckcraft_model::Shape]) -> Vec<CameoBox<'_>> {
    fn walk<'a>(
        shapes: &'a [deckcraft_model::Shape],
        parent: deckcraft_geom::Affine,
        hidden: bool,
        depth: usize,
        out: &mut Vec<CameoBox<'a>>,
        groups: &[(ShapeId, deckcraft_geom::Xfrm, deckcraft_geom::Affine)],
    ) {
        if depth > 32 {
            return;
        }
        for sh in shapes {
            let hidden = hidden || sh.hidden;
            let Some(x) = sh.xfrm else { continue };
            match &sh.kind {
                deckcraft_model::ShapeKind::Group { children, child } if !hidden => {
                    let ch = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                    let local = deckcraft_geom::group_child_affine(&x, ch);
                    let gm = parent * local;
                    let mut gchain = groups.to_vec();
                    gchain.push((sh.id, x, local));
                    walk(children, gm, hidden, depth + 1, out, &gchain);
                }
                deckcraft_model::ShapeKind::Picture { .. } if !hidden && sh.is_cameo() => {
                    out.push(CameoBox { shape: sh, xfrm: x, parent, groups: groups.to_vec() });
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(shapes, deckcraft_geom::Affine::IDENTITY, false, 0, &mut out, &[]);
    out
}

/// The live frame in one Cameo as paint shapes: a dark backing over the Camera Shape's own
/// triangles, then the textured mesh. Holes in the Camera Shape (Donut, Frame) stay unpainted in
/// both meshes.
fn cameo_shapes(
    texture: &TextureHandle,
    shape: &Shape,
    x: Xfrm,
    opacity: f64,
    reveal: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
) -> Vec<egui::Shape> {
    let fills = cameo_fills(shape, x.w, x.h);
    if fills.iter().all(|fill| fill.contours.is_empty()) {
        return vec![];
    }
    let picture_alpha = match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0).clamp(0.0, 1.0),
        _ => 1.0,
    };
    let opacity = (opacity * picture_alpha).clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return vec![];
    }
    let tint = Color32::from_white_alpha((opacity * 255.0).round() as u8);
    let crop = match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.crop,
        _ => [0.0; 4],
    };
    let mesh = cameo_mesh(&fills, x, crop, texture.id(), texture.size(), tint, reveal, to_screen);
    if mesh.is_empty() {
        return vec![];
    }
    // A dark backing over the same triangles, so a frame that arrives with transparency or not at
    // all still reads as a camera and never covers the slide outside the Camera Shape. `PathShape`
    // fill would only be correct for convex outlines, and Camera Shape offers concave presets.
    // At full opacity a dark backing makes transparent frames read as a camera. Under an animation
    // opacity the camera must be a single layer: a half-opacity backing plus a half-opacity image
    // would leave 25% of the backing over the slide instead of 50% of the camera.
    if opacity < 1.0 {
        return vec![egui::Shape::mesh(mesh)];
    }
    let mut backing = Mesh::default();
    backing.indices.clone_from(&mesh.indices);
    backing.vertices =
        mesh.vertices.iter().map(|v| egui::epaint::Vertex { pos: v.pos, uv: Pos2::ZERO, color: Color32::from_black_alpha(tint.a()) }).collect();
    vec![egui::Shape::mesh(backing), egui::Shape::mesh(mesh)]
}

/// Paint the live frame in one Cameo, the caller clipping the painter: the caller owns clipping
/// because a Cameo may hang over the slide's edge or out of the zoom window.
pub(crate) fn paint_cameo_clipped(
    painter: &egui::Painter,
    texture: &TextureHandle,
    shape: &Shape,
    x: Xfrm,
    opacity: f64,
    reveal: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
) {
    painter.extend(cameo_shapes(texture, shape, x, opacity, reveal, to_screen));
}

/// One filled group of the Camera Shape's outline: its contours in shape-local space (`0..w`,
/// `0..h`) and whether the opening is an even-odd hole, as Donut and Frame draw it.
pub(crate) struct CameoFill {
    pub(crate) contours: Vec<Vec<Point>>,
    pub(crate) even_odd: bool,
}

/// The effective alpha of a live Cameo: picture transparency times any animation opacity applied
/// by the caller. A zero-alpha Cameo must not join the live layer list.
pub(crate) fn live_alpha(shape: &Shape) -> f64 {
    match &shape.kind {
        deckcraft_model::ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// Whether a Cameo's box has a drawable area: a zero or malformed size paints no frame, so such
/// a Cameo is not a live layer either.
fn drawable_size(w: f64, h: f64) -> bool {
    w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
}

/// The Camera Shape's filled outline, flattened and grouped by fill rule, so a curved or holed
/// preset masks the frame instead of showing its box's corners or filling its opening.
pub(crate) fn cameo_fills(shape: &Shape, w: f64, h: f64) -> Vec<CameoFill> {
    if !drawable_size(w, h) {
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
#[allow(clippy::too_many_arguments)] // the mesh needs the fills, placement, texture, crop, reveal and tint together
fn cameo_mesh(
    fills: &[CameoFill],
    x: Xfrm,
    crop: [f64; 4],
    tex: egui::TextureId,
    tex_size: [usize; 2],
    tint: Color32,
    reveal: Option<[f64; 4]>,
    to_screen: &dyn Fn(Point) -> Pos2,
) -> Mesh {
    let cover = cover_uv(Rect::from_min_size(Pos2::ZERO, vec2(x.w as f32, x.h as f32)), tex_size);
    let [l, t, r, b] = crop.map(|v| if v.is_finite() { v.clamp(-1.0, 0.99) as f32 } else { 0.0 });
    let cropped = crop.iter().any(|v| *v != 0.0);
    // Negative crop values are padding: the picture occupies an inset rectangle and the rest of
    // the Camera Shape stays transparent. Positive values keep selecting a rectangle of the frame.
    let pad = (l < 0.0 || t < 0.0 || r < 0.0 || b < 0.0).then_some({
        let l = f64::from(l);
        let t = f64::from(t);
        let r = f64::from(r);
        let b = f64::from(b);
        let fw = x.w / (1.0 - l - r).max(1e-6);
        let fh = x.h / (1.0 - t - b).max(1e-6);
        [-l * fw, -t * fh, -l * fw + fw, -t * fh + fh]
    });
    let uv_at = |p: Point| {
        let u = (p.x / x.w).clamp(0.0, 1.0) as f32;
        let v = (p.y / x.h).clamp(0.0, 1.0) as f32;
        if let Some([x0, y0, x1, y1]) = pad {
            let u = ((p.x - x0) / (x1 - x0).max(1e-6)).clamp(0.0, 1.0) as f32;
            let v = ((p.y - y0) / (y1 - y0).max(1e-6)).clamp(0.0, 1.0) as f32;
            pos2(u, v)
        } else if cropped {
            // A crop selects a rectangle of the whole frame; it is not a zoom inside the
            // centre-cover window. This matches the rendered picture's `crop_dest`.
            pos2(l + u * (1.0 - l - r).max(0.01), t + v * (1.0 - t - b).max(0.01))
        } else {
            pos2(cover.min.x + u * cover.width(), cover.min.y + v * cover.height())
        }
    };
    let mut mesh = Mesh::with_texture(tex);
    for fill in fills {
        let locals: Vec<Vec<Point>> = fill
            .contours
            .iter()
            .map(|contour| match reveal {
                Some(clip) => clip_contour(contour, x.w, x.h, clip),
                None => contour.clone(),
            })
            .collect();
        let screen: Vec<Vec<Pos2>> = locals.iter().map(|local| local.iter().map(|p| to_screen(*p)).collect()).collect();
        // A triangle whose samples straddle a hole boundary is split until it is wholly inside or
        // outside the fill: an outer triangle covering a small opening is cut out instead of being
        // kept because its centre happens to lie in the ring.
        const DEPTH: u8 = 7;
        for (ci, _) in fill.contours.iter().enumerate() {
            let points = &screen[ci];
            let local = &locals[ci];
            if points.len() < 3 {
                continue;
            }
            for [a, b, c] in triangulate_polygon(points) {
                let corner = |idx: u32| Corner { screen: points[idx as usize], local: local[idx as usize] };
                let tri = [corner(a), corner(b), corner(c)];
                if let Some(rect) = pad {
                    // Clip the geometry to the picture rectangle: interpolating vertex alpha would
                    // smear transparency across the image instead of cutting the padding off.
                    let poly: Vec<Point> = clip_to_rect(&tri.map(|c| c.local), rect);
                    if poly.len() >= 3 {
                        let corners: Vec<Corner> = poly.iter().map(|p| Corner { screen: to_screen(*p), local: *p }).collect();
                        for k in 1..corners.len() - 1 {
                            emit_filled(&mut mesh, [corners[0], corners[k], corners[k + 1]], &screen, ci, fill.even_odd, DEPTH, tint, None, &uv_at);
                        }
                    }
                } else {
                    emit_filled(&mut mesh, tri, &screen, ci, fill.even_odd, DEPTH, tint, None, &uv_at);
                }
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
    pad: Option<[f64; 4]>,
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
            let color = corner_color(corner.local, tint, pad);
            mesh.vertices.push(egui::epaint::Vertex { pos: corner.screen, uv: uv_at(corner.local), color });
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
                let color = corner_color(corner.local, tint, pad);
                mesh.vertices.push(egui::epaint::Vertex { pos: corner.screen, uv: uv_at(corner.local), color });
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
            emit_filled(mesh, tri, screen, source, even_odd, next, tint, pad, uv_at);
        }
    }
}

/// Sutherland-Hodgman clip of a polygon to an axis-aligned rectangle in shape-local space.
fn clip_to_rect(points: &[Point], [x0, y0, x1, y1]: [f64; 4]) -> Vec<Point> {
    fn edge(poly: &[Point], inside: impl Fn(Point) -> bool, cross: impl Fn(Point, Point) -> Point) -> Vec<Point> {
        let mut out = Vec::with_capacity(poly.len() + 1);
        for (i, &cur) in poly.iter().enumerate() {
            let prev = poly[(i + poly.len() - 1) % poly.len()];
            if inside(cur) {
                if !inside(prev) {
                    out.push(cross(prev, cur));
                }
                out.push(cur);
            } else if inside(prev) {
                out.push(cross(prev, cur));
            }
        }
        out
    }
    let mut poly = points.to_vec();
    poly = edge(&poly, |p| p.x >= x0, |a, b| Point::new(x0, a.y + (b.y - a.y) * (x0 - a.x) / (b.x - a.x)));
    poly = edge(&poly, |p| p.x <= x1, |a, b| Point::new(x1, a.y + (b.y - a.y) * (x1 - a.x) / (b.x - a.x)));
    poly = edge(&poly, |p| p.y >= y0, |a, b| Point::new(a.x + (b.x - a.x) * (y0 - a.y) / (b.y - a.y), y0));
    poly = edge(&poly, |p| p.y <= y1, |a, b| Point::new(a.x + (b.x - a.x) * (y1 - a.y) / (b.y - a.y), y1));
    poly
}

/// A vertex inside the picture rectangle keeps the tint; a padding vertex is transparent.
fn corner_color(local: Point, tint: Color32, pad: Option<[f64; 4]>) -> Color32 {
    match pad {
        Some([x0, y0, x1, y1]) if local.x < x0 || local.y < y0 || local.x > x1 || local.y > y1 => Color32::TRANSPARENT,
        _ => tint,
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
    // Closing the last presentation leaves the start screen: release the editor's preview too,
    // while `set_preview(false)` keeps the remembered device in `request` for the next open.
    if doc.is_none() {
        app.camera.set_preview(false);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use deckcraft_media::camera::testing::FakeCamera;

    fn started(fake: &FakeCamera) -> CameraHost {
        let mut host = CameraHost::new(Some(Box::new(fake.clone())));
        host.set_preview(true);
        host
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
        // Ten frames: the shared latest frame wins without a backlog.
        for _ in 0..10 {
            fake.push_frame();
        }
        host.tick(&ctx);
        let shown = host.frame().expect("a frame");
        assert_eq!(shown.seq, 9, "the newest frame is kept");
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

    /// A rotated Cameo inside a non-uniformly scaled group needs the full group affine: the
    /// flattened `Xfrm` path loses the skew and paints a differently shaped live frame.
    #[test]
    fn a_grouped_cameo_keeps_the_group_affine() {
        use deckcraft_model::{Cameo, Geom, Shape, ShapeId, ShapeKind, style::PictureFill};
        let mut child_xfrm = Xfrm::new(10.0, 10.0, 50.0, 50.0);
        child_xfrm.rot = 45.0;
        let child = Shape {
            id: ShapeId(1),
            name: "Camera".into(),
            xfrm: Some(child_xfrm),
            kind: ShapeKind::Picture { fill: PictureFill::default() },
            geom: Geom::preset("ellipse"),
            cameo: Some(Cameo::live()),
            ..Shape::default()
        };
        let group = Shape {
            id: ShapeId(2),
            name: "group".into(),
            xfrm: Some(Xfrm::new(0.0, 0.0, 200.0, 100.0)),
            kind: ShapeKind::Group { children: vec![child], child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            geom: Geom::preset("rect"),
            ..Shape::default()
        };
        let boxes = cameo_boxes(std::slice::from_ref(&group));
        assert_eq!(boxes.len(), 1, "the grouped Cameo is found");
        let m = boxes[0].parent * boxes[0].xfrm.affine();
        let origin = m * Point::new(0.0, 0.0);
        let ex = m * Point::new(1.0, 0.0) - origin;
        let ey = m * Point::new(0.0, 1.0) - origin;
        assert!((ex.x * ey.x + ex.y * ey.y).abs() > 1e-3, "the non-uniform group scale skews the child: ex={ex:?} ey={ey:?}");
    }

    /// A reveal clip keeps the Cameo's own outline: disclosed mesh vertices stay inside the rect.
    #[test]
    fn a_reveal_clips_the_cameo_mesh() {
        let shape = deckcraft_model::Shape {
            id: deckcraft_model::ShapeId(1),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: deckcraft_model::ShapeKind::Picture { fill: Default::default() },
            geom: deckcraft_model::Geom::preset("ellipse"),
            cameo: Some(deckcraft_model::Cameo::live()),
            ..Default::default()
        };
        let x = Xfrm::new(0.0, 0.0, 100.0, 100.0);
        let to_screen = |p: Point| egui::pos2(p.x as f32, p.y as f32);
        let mesh = cameo_mesh(
            &cameo_fills(&shape, x.w, x.h),
            x,
            [0.0; 4],
            egui::TextureId::Managed(0),
            [1, 1],
            Color32::WHITE,
            Some([0.25, 0.0, 0.75, 1.0]),
            &to_screen,
        );
        assert!(!mesh.indices.is_empty(), "the reveal keeps part of the ellipse");
        for v in &mesh.vertices {
            assert!(v.pos.x >= 25.0 - 0.01 && v.pos.x <= 75.0 + 0.01, "{:?} outside the reveal", v.pos);
        }
    }

    /// A delayed wipe's empty reveal rectangle at progress zero is not a live layer, even when it
    /// is inherited from an enclosing group: the base render keeps the upper shapes' overlay.
    #[test]
    fn an_empty_reveal_clip_is_not_painted_or_counted_live() {
        assert!(clip_is_empty([0.0, 0.0, 0.0, 1.0]));
        assert!(clip_is_empty([0.5, 0.0, 0.4, 1.0]));
        assert!(clip_is_empty([0.0, f64::NAN, 1.0, 1.0]), "a malformed clip paints nothing");
        assert!(!clip_is_empty([0.0, 0.0, 0.5, 1.0]));
        let mut session = deckcraft_engine::Session::with_new();
        let cameo = session.execute("insert.cameo", &serde_json::json!({})).expect("cameo")["id"].as_u64().expect("id");
        let other = session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [10.0, 10.0, 40.0, 40.0]})).expect("shape")["id"]
            .as_u64()
            .expect("id");
        let group = session.execute("arrange.group", &serde_json::json!({"ids": [cameo, other]})).expect("group")["id"].as_u64().expect("group id");
        session
            .execute(
                "animation.add",
                &serde_json::json!({"effect": "wipe", "class": "entrance", "option": "l", "delay": 1000, "duration": 1000, "ids": [group]}),
            )
            .expect("wipe on the group");
        let slide = session.active().expect("doc").doc.slides[0].clone();
        let tl = deckcraft_anim::Timeline::new(&slide, 960.0, 540.0);
        let boxes = cameo_boxes(&slide.shapes);
        assert_eq!(boxes.len(), 1);
        let st = cameo_state_at(&boxes[0], &tl, 1.0).expect("the group is still visible at the delay boundary");
        assert!(st.visible && st.opacity > 0.0, "a delayed wipe starts visible");
        assert!(st.clip.is_some_and(clip_is_empty), "its progress-zero reveal is empty: {:?}", st.clip);
    }

    /// A Cameo with no drawable area paints no frame, so it is not a live layer either: the base
    /// render must keep its placeholder and the shapes above it, or they disappear.
    #[test]
    fn a_zero_size_cameo_is_not_counted_as_live() {
        let mut session = deckcraft_engine::Session::with_new();
        let cameo =
            session.execute("insert.cameo", &serde_json::json!({"rect": [10.0, 10.0, 40.0, 40.0]})).expect("cameo")["id"].as_u64().expect("id");
        let slide = session.active().expect("doc").doc.slides[0].clone();
        let boxes = cameo_boxes(&slide.shapes);
        assert_eq!(boxes.len(), 1, "the cameo is on the slide");
        assert!(cameo_is_live(&boxes[0], None), "a Cameo with a size is a live layer");
        session.execute("shape.resize", &serde_json::json!({"ids": [cameo], "w": 0.0})).expect("resize");
        let slide = session.active().expect("doc").doc.slides[0].clone();
        let boxes = cameo_boxes(&slide.shapes);
        assert_eq!(boxes.len(), 1, "the cameo is still on the slide");
        assert!(!cameo_is_live(&boxes[0], None), "a zero-size Cameo paints no frame, so it is not a live layer");
        assert!(cameo_fills(boxes[0].shape, boxes[0].xfrm.w, boxes[0].xfrm.h).is_empty(), "and it has no geometry to paint");
    }

    /// Overlapping video rectangles mask the band once: the union is split into disjoint cells.
    #[test]
    fn overlapping_overlay_rects_are_masked_once() {
        let a = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let b = egui::Rect::from_min_max(pos2(50.0, 50.0), pos2(150.0, 150.0));
        let mesh =
            masked_overlay(egui::TextureId::Managed(0), &[], &[a, b], egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 200.0))).expect("a mask");
        let egui::Shape::Mesh(mesh) = mesh else { panic!("a mesh") };
        assert_eq!(mesh.vertices.len(), 28, "seven disjoint union cells, four vertices each: {:?}", mesh.vertices);
        assert_eq!(mesh.indices.len(), 42, "each cell is two triangles");
    }

    #[test]
    fn overlapping_cameo_masks_union_once() {
        let quad = || {
            let mut m = egui::Mesh::with_texture(egui::TextureId::Managed(0));
            for p in [pos2(0.0, 0.0), pos2(100.0, 0.0), pos2(100.0, 100.0), pos2(0.0, 100.0)] {
                m.vertices.push(egui::epaint::Vertex { pos: p, uv: pos2(0.0, 0.0), color: Color32::WHITE });
            }
            m.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            m
        };
        let a = quad();
        let b = quad();
        let shape =
            masked_overlay(egui::TextureId::Managed(0), &[a, b], &[], egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 200.0))).expect("a mask");
        let egui::Shape::Mesh(mesh) = shape else { panic!("a mesh") };
        assert_eq!(mesh.vertices.len(), 6, "one quad is two triangles, three vertices each");
        assert_eq!(mesh.indices.len(), 6, "one quad is two triangles");
        let area: f32 = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let (a, b, c) = (mesh.vertices[t[0] as usize].pos, mesh.vertices[t[1] as usize].pos, mesh.vertices[t[2] as usize].pos);
                ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() * 0.5
            })
            .sum();
        assert!((area - 10_000.0).abs() < 1.0, "covered area is the 100x100 union once: {area}");
    }

    #[test]
    fn cameo_mask_union_preserves_holes() {
        let outer = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let hole = vec![[30.0, 30.0], [70.0, 30.0], [70.0, 70.0], [30.0, 70.0]];
        let tris = triangulate_shape(&[outer, hole]);
        let area: f64 = tris.iter().map(|[a, b, c]| ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() * 0.5).sum();
        assert!((area - (10_000.0 - 1_600.0)).abs() < 1.0, "ring area keeps the hole open: {area}");
        for tri in &tris {
            let cx = (tri[0][0] + tri[1][0] + tri[2][0]) / 3.0;
            let cy = (tri[0][1] + tri[1][1] + tri[2][1]) / 3.0;
            assert!(!(cx > 30.0 && cx < 70.0 && cy > 30.0 && cy < 70.0), "no triangle overlaps the hole: {tri:?}");
        }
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

    /// A Cameo the animation preview has not revealed yet paints no live frame: the canvas keeps
    /// no camera layer where the preview hides the Cameo, matching `live_cameo_ids`.
    #[test]
    fn a_hidden_animation_state_paints_no_live_cameo_frame() {
        let mut session = deckcraft_engine::Session::with_new();
        let cameo = session.execute("insert.cameo", &serde_json::json!({})).expect("cameo")["id"].as_u64().expect("id");
        session
            .execute(
                "animation.add",
                &serde_json::json!({"effect": "fade", "class": "entrance", "ids": [cameo], "start": "onClick", "delay": 1000, "duration": 500}),
            )
            .expect("entrance fade");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.run_steps(2);
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        h.state_mut().run("animation.preview", serde_json::json!({})).expect("preview");
        h.state_mut().hold_anim_preview(Some(0.0)).expect("hold");
        h.run_steps(2);
        assert_eq!(h.state().anim_preview_report().map(|(_, at, _)| at), Some(0.0), "the preview is held before the entrance");
        let view = craft::behavior::CanvasView::new(h.ctx.content_rect(), Point::ZERO, 1.0);
        assert!(live_cameo_ids(h.state_mut()).is_empty(), "the unrevealed Cameo is not a live layer");
        assert!(preview_layers(h.state_mut(), &view).is_empty(), "the unrevealed Cameo paints no live frame");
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
        let skip = crate::show::render::below_live(&doc, 0, &cameo);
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
        // Start editing the shape above the Cameo: the overlay must refresh for the edit.
        h.state_mut().session.active_mut().expect("document").selection.text = Some(TextSel { shape: above, ..Default::default() });
        h.run_steps(5);
        assert!(h.state().camera.over.iter().any(|o| o.5.is_some()), "editing above the Cameo gets its own overlay");
        // End the edit again: the unedited slice is used again.
        h.state_mut().session.active_mut().expect("document").selection.text = None;
        h.run_steps(5);
        assert!(h.state().camera.over.iter().any(|o| o.5.is_none()), "ending the edit restores the unedited overlay");
    }

    /// Editing the slide replaces its allocation (copy-on-write): the overlay cache keeps only the
    /// current slide's textures, so edits do not accrue a full-slide texture per revision.
    #[test]
    fn editing_the_slide_evicts_overlays_from_the_previous_allocation() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("insert.cameo", &serde_json::json!({})).expect("cameo");
        session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]})).expect("a shape above the Cameo");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        let before: Vec<usize> = h.state().camera.over.iter().map(|o| o.0).collect();
        assert!(!before.is_empty(), "shapes above the Cameo get an overlay");
        // An edit replaces the slide's Arc (copy-on-write), giving the overlay a new identity.
        h.state_mut().session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [10.0, 10.0, 50.0, 50.0]})).expect("edit");
        h.run_steps(5);
        let doc = h.state().session.active().unwrap().doc.clone();
        let current = std::sync::Arc::as_ptr(&doc.slides[0]) as usize;
        let after: Vec<usize> = h.state().camera.over.iter().map(|o| o.0).collect();
        assert!(!after.is_empty(), "the current slide still has its overlay");
        assert!(after.iter().all(|p| *p == current), "previous allocations are evicted: old={before:?} after={after:?} current={current}");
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let plain = cameo_mesh(&polys, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
        let cropped = cameo_mesh(&polys, x, [0.5, 0.0, 0.0, 0.0], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let mesh = cameo_mesh(&fills, x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let flat = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
        x.rot = 45.0;
        let turned = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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
        let mesh = cameo_mesh(&cameo_fills(&shape, x.w, x.h), x, [0.0; 4], egui::TextureId::User(1), [640, 480], Color32::WHITE, None, &placed(x));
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

    /// A `cameo.preview` request that turns capture off ignores its `device` even when the toggle
    /// was implied: `{"on": false, "device": "cam-3"}` must not switch the remembered camera.
    #[test]
    fn a_preview_request_that_turns_capture_off_ignores_the_device() {
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default())), ..crate::Services::default() };
        let mut app = crate::test_harness::test_app(crate::Session::new(), services);
        app.apply_camera_request(Some(true), Some("cam-2".into()));
        assert!(app.camera.preview_on());
        assert_eq!(app.camera.device().map(String::as_str), Some("cam-2"));
        app.apply_camera_request(Some(false), Some("cam-3".into()));
        assert!(!app.camera.preview_on());
        assert_eq!(app.camera.device().map(String::as_str), Some("cam-2"), "turning the preview off keeps its device");
        app.apply_camera_request(None, Some("cam-4".into()));
        assert!(app.camera.preview_on(), "toggle from off starts the preview");
        assert_eq!(app.camera.device().map(String::as_str), Some("cam-4"), "turning it on applies the requested device");
    }

    /// Closing the last presentation leaves the start screen: the editor's camera preview stops
    /// with the document it belonged to, while the remembered device choice stays for the next one.
    #[test]
    fn closing_the_last_presentation_stops_the_preview_and_keeps_the_device() {
        let fake = FakeCamera::default();
        let services = crate::Services { camera_in: Some(Box::new(fake.clone())), ..crate::Services::default() };
        let mut app = crate::test_harness::test_app(crate::Session::with_new(), services);
        app.camera.set_device(Some("cam-2".into()));
        app.camera.set_preview(true);
        assert!(app.camera.preview_on());
        assert_eq!(fake.starts(), 1);
        app.session.close_document(0);
        assert!(app.session.active().is_none(), "the last presentation closed");
        wants_show_camera(&mut app, None);
        assert!(!app.camera.preview_on(), "the editor preview stops on the start screen");
        assert_eq!(app.camera.device().map(String::as_str), Some("cam-2"), "the remembered device choice stays");
        assert_eq!(fake.stops(), 1);
    }

    /// A Cameo inside a group fading on the animation preview is baked into the slide render
    /// instead of painted as a live UI layer, so the group's opacity composites both together.
    #[test]
    fn a_cameo_in_a_fading_group_is_baked_into_the_editor_render() {
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("slide.layout", &serde_json::json!({"layout": "blank"})).unwrap();
        let rect = session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [10.0, 10.0, 200.0, 100.0]})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let cameo = session.execute("insert.cameo", &serde_json::json!({"rect": [10.0, 10.0, 100.0, 100.0]})).unwrap()["id"].as_u64().unwrap();
        session.execute("edit.select", &serde_json::json!({"ids": [rect, cameo]})).unwrap();
        let group = session.execute("arrange.group", &serde_json::json!({})).unwrap()["id"].as_u64().unwrap();
        session
            .execute(
                "animation.add",
                &serde_json::json!({"effect": "fade", "class": "entrance", "ids": [group], "start": "withPrevious", "duration": 1000}),
            )
            .unwrap();
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        h.state_mut().run("animation.preview", serde_json::json!({})).expect("preview");
        h.state_mut().hold_anim_preview(Some(0.5)).expect("hold half-way through the fade");
        h.run_steps(2);
        let view = craft::behavior::CanvasView::new(h.ctx.content_rect(), Point::ZERO, 1.0);
        assert_eq!(baked_cameo_ids(h.state_mut()), vec![ShapeId(cameo as u32)], "the fading group's Cameo is baked into the slide render");
        assert!(live_cameo_ids(h.state_mut()).is_empty(), "and is not also a separate live layer");
        assert!(preview_layers(h.state_mut(), &view).is_empty(), "no live camera mesh is painted over the fading group");
        h.state_mut().hold_anim_preview(Some(1.5)).expect("hold after the fade");
        h.run_steps(2);
        assert!(baked_cameo_ids(h.state_mut()).is_empty(), "an opaque group needs no baking");
        assert_eq!(live_cameo_ids(h.state_mut()), vec![ShapeId(cameo as u32)], "the Cameo paints live again");
    }

    /// A crop that moves the picture wholly outside the Camera Shape paints an empty mesh: the
    /// Cameo is not a live layer, so shapes above it are not suppressed.
    #[test]
    fn a_crop_that_empties_the_camera_mesh_is_not_a_live_cameo() {
        let mut session = deckcraft_engine::Session::with_new();
        let cameo = session.execute("insert.cameo", &serde_json::json!({})).expect("cameo")["id"].as_u64().expect("id");
        session
            .execute("picture.crop", &serde_json::json!({"ids": [cameo], "left": -1.0, "top": -1.0, "right": 0.95, "bottom": 0.95}))
            .expect("crop");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        let view = craft::behavior::CanvasView::new(h.ctx.content_rect(), Point::ZERO, 1.0);
        assert!(live_cameo_ids(h.state_mut()).is_empty(), "an empty camera mesh is not eligible to suppress shapes");
        assert!(preview_layers(h.state_mut(), &view).is_empty(), "and it paints no live frame");
    }

    /// A Swivel entrance at its zero crossing collapses the live mesh to a line: the skip list and
    /// the painted layers must agree, so the base render keeps the shapes above the Cameo.
    #[test]
    fn a_swivel_zero_crossing_keeps_the_shapes_above_the_cameo_visible() {
        let mut session = deckcraft_engine::Session::with_new();
        let cameo = session.execute("insert.cameo", &serde_json::json!({})).expect("cameo")["id"].as_u64().expect("id");
        session.execute("shape.insert", &serde_json::json!({"preset": "rect", "rect": [0.0, 0.0, 200.0, 200.0]})).expect("a shape above");
        session
            .execute(
                "animation.add",
                &serde_json::json!({"effect": "swivel", "class": "entrance", "ids": [cameo], "start": "onClick", "duration": 1000}),
            )
            .expect("swivel entrance");
        let services = crate::Services { camera_in: Some(Box::new(FakeCamera::default().sized(64, 48))), ..crate::Services::default() };
        let mut h = crate::test_harness::harness_with(session, services, egui_kittest::Harness::builder().with_size(vec2(1000.0, 700.0)), |_| {});
        h.run_steps(2);
        h.state_mut().camera.set_preview(true);
        h.run_steps(5);
        assert!(h.state().camera.texture().is_some(), "the fake camera uploaded a frame");
        h.state_mut().run("animation.preview", serde_json::json!({})).expect("preview");
        let view = craft::behavior::CanvasView::new(h.ctx.content_rect(), Point::ZERO, 1.0);
        // At 390 ms the swivel outline still has width: the Cameo is live and paints a layer.
        h.state_mut().hold_anim_preview(Some(0.39)).expect("hold");
        h.run_steps(2);
        assert!(!live_cameo_ids(h.state_mut()).is_empty(), "the Cameo is live before the zero crossing");
        assert!(!preview_layers(h.state_mut(), &view).is_empty(), "and paints a layer");
        // At 400 ms and 800 ms the outline collapses to a line: no layer is painted, so the Cameo
        // must not suppress the shapes above it either.
        for t in [0.4, 0.8] {
            h.state_mut().hold_anim_preview(Some(t)).expect("hold");
            h.run_steps(2);
            assert!(live_cameo_ids(h.state_mut()).is_empty(), "no live layer at {t} s: the base render keeps every shape");
            assert!(preview_layers(h.state_mut(), &view).is_empty(), "and no camera layer is painted at {t} s");
        }
    }
}
