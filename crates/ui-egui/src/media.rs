//! Media playback in the UI host: the [`deckcraft_media::Player`] (audio out + clocks), video
//! feeds and their textures, the editor's media control bar, and the engine's `media.*` requests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::ui::primitives::{CachedTexture, Revision, Serials, TextureStore, TextureStoreOptions};
use deckcraft_engine::{MediaStatus, Session};
use deckcraft_geom::{Affine, Point, Xfrm, group_child_affine};
use deckcraft_media::{AudioOut, ClipParams, Frame, PlayState, Player, VideoFeed, VoiceSpec, VoiceStatus};
use deckcraft_model::{MediaClip, Presentation, Shape, ShapeId, ShapeKind};
use egui::{Color32, Pos2, Rect, pos2, vec2};

/// Video shapes that get a decoder at once; more play their sound without a picture.
const MAX_VIDEO_FEEDS: usize = 16;

/// Who started a voice: the editor's stops when you leave its slide or deselect it, the slide
/// show manages its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Editor,
    Show,
}

struct Video {
    feed: Option<VideoFeed>,
    frame: Option<Arc<Frame>>,
    tex: Option<CachedTexture>,
}

/// A voice started for one shape in one presentation.
struct Owned {
    owner: Owner,
    clip: MediaClip,
    /// Address of the source bytes this voice was started with.
    source: usize,
    /// Which play started this voice (see [`MediaHost::play_count`]).
    play: u64,
}

/// A probed duration. `source` keeps that allocation alive so a later buffer cannot reuse the
/// address and inherit this length.
struct Probed {
    source: Arc<Vec<u8>>,
    duration: f64,
}

pub struct MediaHost {
    serials: Serials,
    player: Player,
    /// Presentation the voices and GIF clocks belong to. `None` before the first document is
    /// bound, and after the last one closes.
    doc: Option<u64>,
    owners: HashMap<ShapeId, Owned>,
    videos: HashMap<ShapeId, Video>,
    /// Probed durations keyed by the source allocation (media imported without a length).
    durations: HashMap<usize, Probed>,
    /// Animated GIF clocks for `doc`: when each started and, while paused, the time it holds.
    gifs: HashMap<ShapeId, (f64, Option<f64>)>,
    /// Plays started so far: each voice knows which one started it.
    plays: u64,
}

/// An animated GIF picture on a slide: its box, play time, frame and seconds to the next frame.
pub struct Gif {
    pub id: ShapeId,
    pub rect: deckcraft_geom::Xfrm,
    pub t: f64,
    pub frame: usize,
    pub next: f64,
    pub paused: bool,
}

/// Pictures in `shapes` and in their groups, each with its xfrm in slide space. `group` is the
/// enclosing group's slide-space xfrm and child space.
fn collect_pictures<'a>(shapes: &'a [Shape], group: Option<(Xfrm, Xfrm)>, depth: usize, out: &mut Vec<(&'a Shape, Xfrm)>) {
    if depth > 32 {
        return;
    }
    for sh in shapes {
        let Some(x) = sh.xfrm else { continue };
        let x = match group {
            Some((gx, ch)) => deckcraft_engine::cmd::arrange::child_to_parent(&gx, &ch, &x),
            None => x,
        };
        match &sh.kind {
            ShapeKind::Picture { .. } => out.push((sh, x)),
            ShapeKind::Group { children, child } => collect_pictures(children, Some((x, *child)), depth + 1, out),
            _ => {}
        }
    }
}

impl Default for MediaHost {
    fn default() -> Self {
        MediaHost::new(None)
    }
}

fn key(id: ShapeId) -> u64 {
    id.0 as u64
}

impl MediaHost {
    pub fn new(out: Option<Box<dyn AudioOut>>) -> MediaHost {
        MediaHost {
            serials: Default::default(),
            player: Player::new(out),
            doc: None,
            owners: HashMap::new(),
            videos: HashMap::new(),
            durations: HashMap::new(),
            gifs: HashMap::new(),
            plays: 0,
        }
    }

    /// Bind playback to the open presentation. `None` (nothing open) stops every voice. Switching
    /// to a different document stops the previous one's voices and GIF clocks, so a shape id that
    /// exists in both decks cannot keep the old clip.
    pub fn set_document(&mut self, uid: Option<u64>) {
        if self.doc == uid {
            return;
        }
        if uid.is_none() || self.doc.is_some() {
            self.stop_voices();
            self.gifs.clear();
        }
        self.doc = uid;
    }

    fn ensure_doc(&mut self, uid: u64) {
        self.set_document(Some(uid));
    }

    fn stop_voices(&mut self) {
        self.player.stop_all();
        self.owners.clear();
        self.videos.clear();
    }

    /// Length of `bytes` in seconds, remembered for this allocation. The map keeps the bytes, and
    /// stays within 16 entries.
    fn duration_of(&mut self, bytes: &Arc<Vec<u8>>) -> f64 {
        let media_key = Arc::as_ptr(bytes) as usize;
        if let Some(hit) = self.durations.get(&media_key) {
            return hit.duration;
        }
        if self.durations.len() >= 16 {
            let drop_key = self
                .durations
                .iter()
                .find(|(_, p)| Arc::strong_count(&p.source) <= 1)
                .map(|(k, _)| *k)
                .or_else(|| self.durations.keys().next().copied());
            if let Some(k) = drop_key {
                self.durations.remove(&k);
            }
        }
        let duration = deckcraft_media::probe(bytes).map(|i| i.duration()).unwrap_or(0.0);
        self.durations.insert(media_key, Probed { source: Arc::clone(bytes), duration });
        duration
    }

    /// The animated GIF pictures on slide `index` at `now`: each plays from when it was
    /// first shown; a paused one holds its time and resumes from it. Clocks belong to `doc_uid`
    /// and are dropped when the open presentation changes.
    pub fn gifs(&mut self, doc_uid: u64, doc: &Presentation, index: usize, now: f64, paused: &HashSet<ShapeId>) -> Vec<Gif> {
        self.ensure_doc(doc_uid);
        let Some(slide) = doc.slides.get(index) else { return vec![] };
        let mut pictures = vec![];
        collect_pictures(&slide.shapes, None, 0, &mut pictures);
        let mut out = vec![];
        for (sh, rect) in pictures {
            let ShapeKind::Picture { fill } = &sh.kind else { continue };
            let Some(item) = doc.media(fill.media).filter(|m| m.data.starts_with(b"GIF8")) else { continue };
            let p = paused.contains(&sh.id);
            let c = self.gifs.entry(sh.id).or_insert((now, None));
            if p && c.1.is_none() {
                c.1 = Some(now - c.0);
            } else if !p && let Some(held) = c.1.take() {
                c.0 = now - held;
            }
            let t = c.1.unwrap_or(now - c.0);
            if let Some((frame, next)) = deckcraft_render::gif_frame(&item.data, &fill.adjust, t) {
                out.push(Gif { id: sh.id, rect, t, frame, next, paused: p });
            }
        }
        out
    }

    /// Replace the audio output (the host injects cpal after start-up).
    pub fn set_output(&mut self, out: Option<Box<dyn AudioOut>>) {
        self.stop_voices();
        self.player = Player::new(out);
    }

    pub fn status(&self, id: ShapeId) -> Option<VoiceStatus> {
        self.player.status(key(id))
    }

    /// Playing or loading (not paused / ended).
    pub fn is_playing(&self, id: ShapeId) -> bool {
        self.status(id).is_some_and(|s| matches!(s.state, PlayState::Playing | PlayState::Loading))
    }

    /// A finite audio voice on the current slide can hold automatic departure until it ends.
    pub(crate) fn playing_slide_audio(&self, doc: &Presentation, index: usize) -> bool {
        self.owners.iter().any(|(&id, voice)| {
            voice.owner == Owner::Show
                && !voice.clip.video
                && !voice.clip.loop_play
                && !voice.clip.play_across_slides
                && clip_on(doc, index, id).is_some_and(|clip| clip.media == voice.clip.media)
                && self.status(id).is_some_and(|status| {
                    status.state == PlayState::Playing && status.error.is_none() && status.duration.is_finite() && status.duration > 0.0
                })
        })
    }

    #[cfg(test)]
    pub(crate) fn wait_for_audio(&self, id: ShapeId) -> bool {
        self.player.wait_loaded(key(id), std::time::Duration::from_secs(5))
    }

    pub fn owner(&self, id: ShapeId) -> Option<Owner> {
        self.owners.get(&id).map(|o| o.owner)
    }

    /// Which play started the voice of `id`: a different number means it was started (or
    /// resumed) again since.
    pub fn play_count(&self, id: ShapeId) -> Option<u64> {
        self.owners.get(&id).map(|o| o.play)
    }

    /// The clip voice `id` was started with.
    pub fn clip(&self, id: ShapeId) -> Option<&MediaClip> {
        self.owners.get(&id).map(|o| &o.clip)
    }

    /// Shapes with a voice (playing, paused or ended).
    pub fn ids(&self) -> Vec<ShapeId> {
        self.owners.keys().copied().collect()
    }

    pub fn any_active(&self) -> bool {
        !self.owners.is_empty()
    }

    /// Start (or resume) shape `id` of presentation `doc_uid` from `from` seconds.
    pub fn play(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, from: Option<f64>, owner: Owner) {
        self.ensure_doc(doc_uid);
        let Some(item) = doc.media(clip.media) else { return };
        let bytes = item.data.clone();
        let media_key = Arc::as_ptr(&bytes) as usize;
        let duration = if clip.duration_ms > 0 { clip.duration_ms as f64 / 1000.0 } else { self.duration_of(&bytes) };
        let spec = VoiceSpec {
            clip: ClipParams::from_ms(clip.trim_start_ms, clip.trim_end_ms, clip.fade_in_ms, clip.fade_out_ms, clip.volume),
            looping: clip.loop_play,
            duration,
            audio: clip.volume > 0.0,
        };
        let source_changed = self.owners.get(&id).is_some_and(|o| o.source != media_key);
        // A shape whose feed could not be had (the cap, a decode error) tries again on each play.
        let feedless = self.videos.get(&id).is_some_and(|v| v.feed.is_none());
        if clip.video && (source_changed || feedless || !self.videos.contains_key(&id)) {
            let feed = self.new_feed(id, &bytes);
            self.videos.insert(id, Video { feed, frame: None, tex: None });
        } else if !clip.video {
            self.videos.remove(&id);
        }
        self.player.play(key(id), media_key as u64, &bytes, spec, from);
        self.plays += 1;
        self.owners.insert(id, Owned { owner, clip: clip.clone(), source: media_key, play: self.plays });
    }

    /// A decoder for the video of shape `id`, within the cap on live decoders; `None` past it or
    /// when the video cannot be decoded (the shape then plays its sound only).
    fn new_feed(&mut self, id: ShapeId, bytes: &Arc<Vec<u8>>) -> Option<VideoFeed> {
        // One decoder and frame queue per video shape: past the cap a shape plays its sound only.
        let mut live = self.videos.iter().filter(|(vid, v)| **vid != id && v.feed.is_some()).count();
        if live >= MAX_VIDEO_FEEDS {
            // Videos that have ended no longer need their decoder: free it and keep the last
            // picture (a replay makes a new feed).
            for (vid, v) in self.videos.iter_mut() {
                if *vid != id && v.feed.is_some() && self.player.status(key(*vid)).is_some_and(|s| s.state == PlayState::Ended) {
                    v.feed = None;
                    live -= 1;
                }
            }
        }
        if live >= MAX_VIDEO_FEEDS {
            log::info!("video {id}: more than {MAX_VIDEO_FEEDS} videos playing; showing no picture");
            None
        } else {
            match VideoFeed::new(bytes.clone()) {
                Ok(f) => Some(f),
                Err(e) => {
                    log::info!("video {id}: {e}");
                    None
                }
            }
        }
    }

    pub fn pause(&mut self, id: ShapeId) {
        self.player.pause(key(id));
    }

    fn same_source(&self, doc: &Presentation, id: ShapeId, clip: &MediaClip) -> bool {
        doc.media(clip.media).is_some_and(|item| self.owners.get(&id).is_some_and(|o| o.source == Arc::as_ptr(&item.data) as usize))
    }

    pub fn toggle(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, owner: Owner) {
        self.ensure_doc(doc_uid);
        if self.is_playing(id) && self.same_source(doc, id, clip) {
            self.pause(id);
        } else {
            self.play(doc_uid, doc, id, clip, None, owner);
        }
    }

    pub fn stop(&mut self, id: ShapeId) {
        self.player.stop(key(id));
        self.owners.remove(&id);
        self.videos.remove(&id);
    }

    pub fn stop_owned(&mut self, owner: Owner) {
        let ids: Vec<ShapeId> = self.owners.iter().filter(|(_, o)| o.owner == owner).map(|(id, _)| *id).collect();
        for id in ids {
            self.stop(id);
        }
    }

    /// Move to `t` seconds; a shape that isn't playing, or whose clip changed, is cued there, paused.
    pub fn seek(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, t: f64, owner: Owner) {
        self.ensure_doc(doc_uid);
        if self.status(id).is_none() || !self.same_source(doc, id, clip) {
            self.play(doc_uid, doc, id, clip, Some(t), owner);
            self.pause(id);
        }
        // A video whose decoder was reclaimed (or refused at the cap) tries for one again, so its picture follows the seek.
        if clip.video && self.videos.get(&id).is_some_and(|v| v.feed.is_none()) {
            let bytes = doc.media(clip.media).map(|m| m.data.clone());
            if let Some(feed) = bytes.and_then(|b| self.new_feed(id, &b))
                && let Some(v) = self.videos.get_mut(&id)
            {
                v.feed = Some(feed);
            }
        }
        self.player.seek(key(id), t);
    }

    /// The current video frame of shape `id`, once one has decoded.
    pub fn texture(&self, id: ShapeId) -> Option<CachedTexture> {
        self.videos.get(&id).and_then(|v| v.tex)
    }

    /// Run the media clocks and apply loop/rewind with monotonic seconds, even when hidden.
    pub fn tick_clock(&mut self, now: f64) {
        self.player.tick(now);
        let mut ended = vec![];
        for (id, owned) in &self.owners {
            if let Some(st) = self.player.status(key(*id))
                && st.state == PlayState::Ended
                && owned.clip.rewind
            {
                ended.push(*id);
            }
        }
        // Rewind after playing: back to the poster.
        for id in ended {
            self.stop(id);
        }
    }

    /// Report the voices after applying hidden cues and whether a media wake is needed.
    pub(crate) fn publish_status(&self, session: &mut Session) -> bool {
        let mut playing = false;
        session.media_status = self
            .owners
            .keys()
            .filter_map(|id| {
                self.player.status(key(*id)).map(|s| {
                    playing |= matches!(s.state, PlayState::Playing | PlayState::Loading);
                    (
                        *id,
                        MediaStatus {
                            state: s.state.name().into(),
                            position_ms: (s.position.max(0.0) * 1000.0).round() as u64,
                            duration_ms: (s.duration.max(0.0) * 1000.0).round() as u64,
                            error: s.error,
                        },
                    )
                })
            })
            .collect();
        playing
    }

    /// Upload due video frames for the pass that is about to draw them. Called only from the real
    /// UI phase: a hidden window accumulates no texture uploads and catches up when it appears.
    pub fn sync_video_textures(&mut self, ctx: &egui::Context) {
        let store = TextureStore::<u64>::in_context(ctx, "deckcraft.media-frames", TextureStoreOptions::frames());
        for (id, v) in &mut self.videos {
            let Some(st) = self.player.status(key(*id)) else { continue };
            let Some(feed) = v.feed.as_mut() else { continue };
            let f = feed.frame_at(st.position);
            if let Some(f) = f
                && v.frame.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &f))
            {
                let img = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.rgba);
                v.tex = Some(store.put(ctx, key(*id), Revision::new(self.serials.mint()), img));
                v.frame = Some(f);
            }
        }
        store.retain(ctx, |id| self.videos.contains_key(&ShapeId(*id as u32)));
    }

    /// Carry out a `media.*` request from the engine for presentation `doc_uid`.
    /// `slide` is the slide the request comes from: shape ids are only unique per slide.
    pub fn request(&mut self, doc_uid: u64, doc: &Presentation, slide: usize, action: &str, (id, ms): (ShapeId, Option<u64>), owner: Owner) {
        self.ensure_doc(doc_uid);
        let Some(clip) = find_clip(doc, id, Some(slide)) else { return };
        let t = ms.map(|v| v as f64 / 1000.0);
        match action {
            "play" => self.play(doc_uid, doc, id, &clip, t, owner),
            "pause" => self.pause(id),
            "toggle" => self.toggle(doc_uid, doc, id, &clip, owner),
            "stop" => self.stop(id),
            "seek" => self.seek(doc_uid, doc, id, &clip, t.unwrap_or(0.0), owner),
            _ => {}
        }
    }
}

/// The clip of media shape `id`. Ids are only unique per slide (the PPTX import numbers each slide
/// afresh), so the `near` slide is searched first, then the rest of the deck.
pub fn find_clip(doc: &Presentation, id: ShapeId, near: Option<usize>) -> Option<MediaClip> {
    near.and_then(|i| clip_on(doc, i, id)).or_else(|| doc.slides.iter().find_map(|s| walk_clip(&s.shapes, id)))
}

/// The clip `id` on slide `index` only (inside groups too).
pub fn clip_on(doc: &Presentation, index: usize, id: ShapeId) -> Option<MediaClip> {
    doc.slides.get(index).and_then(|s| walk_clip(&s.shapes, id))
}

fn walk_clip(shapes: &[deckcraft_model::Shape], id: ShapeId) -> Option<MediaClip> {
    shapes.iter().find_map(|s| match &s.kind {
        ShapeKind::Media(m) if s.id == id => Some(m.clone()),
        ShapeKind::Group { children, .. } => walk_clip(children, id),
        _ => None,
    })
}

/// Whether the voice `id`, playing `clip` (the clip it was started with), keeps playing on slide
/// `to`: the clip plays across slides and `to` doesn't hold another clip under the same id.
pub fn carries_over(clip: &MediaClip, doc: &Presentation, id: ShapeId, to: usize) -> bool {
    clip.play_across_slides && clip_on(doc, to, id).is_none_or(|c| c.media == clip.media)
}

/// Media shapes on slide `index`, including group descendants: (id, box in slide points, clip).
pub fn slide_media(doc: &Presentation, index: usize) -> Vec<(ShapeId, Xfrm, MediaClip)> {
    let Some(s) = doc.slides.get(index) else { return vec![] };
    let mut out = Vec::new();
    collect_media(&s.shapes, None, 0, &mut out);
    out
}

fn collect_media(shapes: &[Shape], group: Option<(Xfrm, Xfrm)>, depth: usize, out: &mut Vec<(ShapeId, Xfrm, MediaClip)>) {
    if depth > 32 {
        return;
    }
    for sh in shapes {
        let Some(x) = sh.xfrm else { continue };
        let x = match group {
            Some((gx, ch)) => deckcraft_engine::cmd::arrange::child_to_parent(&gx, &ch, &x),
            None => x,
        };
        match &sh.kind {
            ShapeKind::Media(clip) => out.push((sh.id, x, clip.clone())),
            ShapeKind::Group { children, child } => collect_media(children, Some((x, *child)), depth + 1, out),
            _ => {}
        }
    }
}

/// Video paint placements, preserving the same nested group affines as the poster renderer.
/// Controls keep using `slide_media`'s editable boxes; a flattened `Xfrm` cannot represent the
/// shear of a rotated child in a non-uniformly scaled group.
pub(crate) fn slide_media_quads(
    doc: &Presentation,
    index: usize,
    view: craft::behavior::CanvasView,
) -> Vec<(ShapeId, [Pos2; 4], &MediaClip)> {
    let mut out = Vec::new();
    if let Some(slide) = doc.slides.get(index) {
        collect_media_quads(&slide.shapes, view.affine(), 0, &mut out);
    }
    out
}

fn collect_media_quads<'a>(shapes: &'a [Shape], parent: Affine, depth: usize, out: &mut Vec<(ShapeId, [Pos2; 4], &'a MediaClip)>) {
    if depth > 32 {
        return;
    }
    for sh in shapes {
        let Some(x) = sh.xfrm else { continue };
        match &sh.kind {
            ShapeKind::Media(clip) if clip.video => {
                let m = parent * x.affine();
                let quad = [(0.0, 0.0), (x.w, 0.0), (x.w, x.h), (0.0, x.h)].map(|(x, y)| {
                    let p = m * Point::new(x, y);
                    pos2(p.x as f32, p.y as f32)
                });
                out.push((sh.id, quad, clip));
            }
            ShapeKind::Group { children, child } => {
                let bounds = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                collect_media_quads(children, parent * group_child_affine(&x, bounds), depth + 1, out);
            }
            _ => {}
        }
    }
}

/// The part of a video frame a picture crop (left, top, right, bottom fractions) leaves visible.
fn crop_uv(crop: [f64; 4]) -> Rect {
    let [l, t, r, b] = crop.map(|v| if v.is_finite() { v.clamp(0.0, 0.99) as f32 } else { 0.0 });
    Rect::from_min_max(pos2(l, t), pos2((1.0 - r).max(l + 0.01), (1.0 - b).max(t + 0.01)))
}

/// Draw the current (including retained) video frame of `id` into the shape's screen corners:
/// letterboxed to the frame's aspect, or cropped and stretched over the whole box.
pub fn paint_frame(shapes: &mut Vec<egui::Shape>, host: &MediaHost, id: ShapeId, quad: [Pos2; 4], crop: [f64; 4]) -> bool {
    let Some(tex) = host.texture(id) else { return false };
    if quad[0].y == quad[1].y && quad[0].x == quad[3].x {
        shapes.push(egui::Shape::rect_filled(Rect::from_points(&quad), egui::CornerRadius::ZERO, Color32::BLACK));
    } else {
        shapes.push(egui::Shape::convex_polygon(quad.to_vec(), Color32::BLACK, egui::Stroke::NONE));
    }
    let mut rect = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let mut uv = tex.uv();
    if crop.iter().any(|v| *v > 0.0) {
        let crop = crop_uv(crop);
        uv = Rect::from_min_max(uv.min + crop.min.to_vec2() * uv.size(), uv.min + crop.max.to_vec2() * uv.size());
    } else {
        // Fit using the shape's edge lengths, not its axis-aligned bounds: turning the shape
        // must not change which edge is letterboxed. This also preserves upright group scaling.
        let (width, height) = (quad[0].distance(quad[1]), quad[0].distance(quad[3]));
        if width > 0.0 && height > 0.0 {
            let (w, h) = (tex.size.width.max(1) as f32, tex.size.height.max(1) as f32);
            let k = (width / w).min(height / h);
            rect = Rect::from_center_size(rect.center(), vec2(w * k / width, h * k / height));
        }
    }
    // The same four vertices and two triangles as egui's image paint; map in place rather than
    // allocating another set of corners or losing rotation/reflection/shear to a bounding rect.
    let mut mesh = egui::Mesh::with_texture(tex.id);
    mesh.add_rect_with_uv(rect, uv, Color32::WHITE);
    for vertex in &mut mesh.vertices {
        vertex.pos = quad[0] + (quad[1] - quad[0]) * vertex.pos.x + (quad[3] - quad[0]) * vertex.pos.y;
    }
    shapes.push(egui::Shape::mesh(mesh));
    true
}

/// Changes whenever a GIF shows another frame (part of the slide texture's cache key).
pub fn gif_key(gifs: &[Gif]) -> u64 {
    gifs.iter().fold(0, |h: u64, g| (h ^ (((g.id.0 as u64) << 32) | g.frame as u64)).wrapping_mul(1099511628211))
}

/// Come back when the next frame of a playing GIF is due.
pub fn gif_repaint(ctx: &egui::Context, gifs: &[Gif]) {
    if let Some(next) = gifs.iter().filter(|g| !g.paused).map(|g| g.next).reduce(f64::min) {
        craft::ui::runtime::frame::request_repaint_after(ctx, next.clamp(0.005, 1.0));
    }
}

/// The play/pause button in the bottom-left corner of a GIF's box `r` (PowerPoint puts it there).
pub fn gif_button_rect(r: Rect) -> Rect {
    let s = 24.0f32.min(r.width() - 8.0).min(r.height() - 8.0).max(12.0);
    Rect::from_min_size(pos2(r.min.x + 6.0, r.max.y - 6.0 - s), vec2(s, s))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use deckcraft_geom::Xfrm;
    use deckcraft_model::style::PictureFill;
    use deckcraft_model::{MediaClip, Presentation, Shape, ShapeId, ShapeKind};

    use super::*;

    fn frame_host(ctx: &egui::Context, id: ShapeId) -> MediaHost {
        let store = TextureStore::<u64>::in_context(ctx, "rotation-test", TextureStoreOptions::pages());
        let texture = store.put(ctx, key(id), Revision::new(1), egui::ColorImage::filled([4, 2], Color32::RED));
        let mut host = MediaHost::default();
        // A retained frame has no live decoder or playing voice; it must still paint.
        host.videos.insert(id, Video { feed: None, frame: None, tex: Some(texture) });
        host
    }

    fn assert_position(actual: Pos2, expected: Pos2) {
        assert!(actual.distance(expected) < 0.001, "frame corner {actual:?}, expected {expected:?}");
    }

    #[test]
    fn video_frame_orientation_and_letterboxing_follow_the_shape() {
        let ctx = egui::Context::default();
        let id = ShapeId(9000);
        let host = frame_host(&ctx, id);
        let texture_uv = host.texture(id).expect("frame").uv();
        let view = craft::behavior::CanvasView::new(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0)), Point::new(100.0, 100.0), 1.5);
        let mut doc = Presentation::default();
        for (rotation, flip_h, flip_v) in [(0.0_f64, false, false), (90.0, false, false), (37.0, true, false), (-24.0, false, true)] {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id,
                xfrm: Some(Xfrm { rot: rotation, flip_h, flip_v, ..Xfrm::new(20.0, 30.0, 160.0, 100.0) }),
                kind: ShapeKind::Media(MediaClip { video: true, ..Default::default() }),
                ..Default::default()
            }];
            let placements = slide_media_quads(&doc, 0, view);
            let [(placed_id, quad, clip)] = placements.as_slice() else { panic!("one video placement") };
            let mut shapes = vec![];
            assert!(paint_frame(&mut shapes, &host, *placed_id, *quad, clip.crop));
            let [background, egui::Shape::Mesh(image)] = shapes.as_slice() else { panic!("frame and letterbox") };
            let background = match background {
                egui::Shape::Path(path) => [path.points[0], path.points[1], path.points[2], path.points[3]],
                egui::Shape::Rect(rect) => [rect.rect.left_top(), rect.rect.right_top(), rect.rect.right_bottom(), rect.rect.left_bottom()],
                _ => panic!("letterbox quad"),
            };
            assert_eq!(image.texture_id, host.texture(id).expect("frame").id);
            let expected = |x: f32, y: f32| {
                let (x, y) = (f64::from(x) - 80.0, f64::from(y) - 50.0);
                let (x, y) = (if flip_h { -x } else { x }, if flip_v { -y } else { y });
                let (sin, cos) = rotation.to_radians().sin_cos();
                view.to_screen(Point::new(100.0 + cos * x - sin * y, 80.0 + sin * x + cos * y))
            };
            for (point, (x, y)) in background.into_iter().zip([(0.0, 0.0), (160.0, 0.0), (160.0, 100.0), (0.0, 100.0)]) {
                assert_position(point, expected(x, y));
            }
            for vertex in &image.vertices {
                let uv = (vertex.uv - texture_uv.min) / texture_uv.size();
                // A 2:1 frame in a 160×100 shape has equal 10-point bars, before rotation.
                assert_position(vertex.pos, expected(160.0 * uv.x, 10.0 + 80.0 * uv.y));
            }
        }
    }

    #[test]
    fn cropped_video_frame_follows_nested_group_affines_without_flattening() {
        let ctx = egui::Context::default();
        let id = ShapeId(9001);
        let host = frame_host(&ctx, id);
        let x = Xfrm { rot: 31.0, flip_v: true, ..Xfrm::new(15.0, 25.0, 80.0, 40.0) };
        let inner = Xfrm { rot: -19.0, flip_h: true, ..Xfrm::new(30.0, 20.0, 160.0, 60.0) };
        let outer = Xfrm { rot: 43.0, ..Xfrm::new(100.0, 80.0, 300.0, 120.0) };
        let child = Xfrm::new(10.0, 5.0, 100.0, 80.0);
        let video = Shape {
            id,
            xfrm: Some(x),
            kind: ShapeKind::Media(MediaClip { video: true, crop: [0.25, 0.125, 0.125, 0.25], ..Default::default() }),
            ..Default::default()
        };
        let group = |id, xfrm, children| Shape { id: ShapeId(id), xfrm: Some(xfrm), kind: ShapeKind::Group { children, child }, ..Default::default() };
        let mut doc = Presentation::default();
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![group(9003, outer, vec![group(9002, inner, vec![video])])];
        let view = craft::behavior::CanvasView::new(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)), Point::new(240.0, 160.0), 1.25);
        let placements = slide_media_quads(&doc, 0, view);
        let [(placed_id, quad, clip)] = placements.as_slice() else { panic!("one grouped video") };
        let mut shapes = vec![];
        assert!(paint_frame(&mut shapes, &host, *placed_id, *quad, clip.crop));
        let [_, egui::Shape::Mesh(image)] = shapes.as_slice() else { panic!("cropped frame") };
        let bounds = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
        // The poster renderer composes each group's child-space map before the child's affine.
        let poster = view.affine() * group_child_affine(&outer, bounds) * group_child_affine(&inner, bounds) * x.affine();
        let texture_uv = host.texture(id).expect("frame").uv();
        let cropped = Rect::from_min_max(pos2(0.25, 0.125), pos2(0.875, 0.75));
        let mut covered = Rect::NOTHING;
        for vertex in &image.vertices {
            let uv = (vertex.uv - texture_uv.min) / texture_uv.size();
            covered.extend_with(uv.to_pos2());
            let local = (uv - cropped.min.to_vec2()) / cropped.size();
            let p = poster * Point::new(f64::from(local.x) * x.w, f64::from(local.y) * x.h);
            assert_position(vertex.pos, pos2(p.x as f32, p.y as f32));
        }
        assert_position(covered.min, cropped.min);
        assert_position(covered.max, cropped.max);
    }

    /// 16-bit mono WAV of a constant level, `secs` long at 8 kHz.
    fn wav_level(secs: f64, amp: f32) -> Vec<u8> {
        let rate = 8_000u32;
        let n = (rate as f64 * secs).round() as usize;
        let data: Vec<u8> = (0..n).flat_map(|_| ((amp * 32767.0) as i16).to_le_bytes()).collect();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    fn deck(shape: u32, bytes: Vec<u8>) -> (Presentation, ShapeId, MediaClip) {
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.wav", "audio/wav", bytes).expect("media");
        let clip = MediaClip { media, volume: 1.0, ..Default::default() };
        let id = ShapeId(shape);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.push(Shape { id, xfrm: Some(Xfrm::new(0.0, 0.0, 120.0, 40.0)), kind: ShapeKind::Media(clip.clone()), ..Default::default() });
        (doc, id, clip)
    }

    /// First mixed sample of shape `id`, after its audio has decoded.
    fn level(host: &MediaHost, id: ShapeId) -> f32 {
        assert!(host.player.wait_loaded(key(id), std::time::Duration::from_secs(5)), "decode");
        let mut buf = vec![0.0f32; 4];
        host.player.render(&mut buf, 1, 8_000);
        buf[0]
    }

    #[test]
    fn playback_follows_the_document_and_the_clip() {
        let (loud_doc, id, loud) = deck(4000, wav_level(0.05, 0.5));
        let (quiet_doc, _, quiet) = deck(4000, wav_level(0.10, 0.25));
        let mut host = MediaHost::new(None);

        host.play(1, &loud_doc, id, &loud, None, Owner::Editor);
        let sample = level(&host, id);
        assert!((sample - 0.5).abs() < 0.02, "loud sample {sample}");
        let dur = host.status(id).map(|s| s.duration).unwrap_or(-1.0);
        assert!((dur - 0.05).abs() < 0.01, "loud duration {dur}");
        let loud_bytes = &loud_doc.media(loud.media).expect("media").data;
        let ptr = Arc::as_ptr(loud_bytes) as usize;
        assert!(host.durations.get(&ptr).is_some_and(|p| Arc::ptr_eq(&p.source, loud_bytes)));

        // Replacing the clip on the same shape plays the new bytes, not the voice already running.
        host.play(1, &quiet_doc, id, &quiet, None, Owner::Editor);
        let sample = level(&host, id);
        assert!((sample - 0.25).abs() < 0.02, "replaced sample {sample}");
        let dur = host.status(id).map(|s| s.duration).unwrap_or(-1.0);
        assert!((dur - 0.10).abs() < 0.01, "replaced duration {dur}");
        assert_eq!(host.player.keys(), vec![key(id)]);

        // A second deck reuses the shape id. Leaving the first deck stops its voice.
        host.set_document(Some(2));
        assert!(host.status(id).is_none(), "the previous document's voice is gone");
        host.play(2, &loud_doc, id, &loud, None, Owner::Editor);
        let sample = level(&host, id);
        assert!((sample - 0.5).abs() < 0.02, "second document sample {sample}");
        let dur = host.status(id).map(|s| s.duration).unwrap_or(-1.0);
        assert!((dur - 0.05).abs() < 0.01, "second document duration {dur}");

        host.set_document(None);
        assert!(host.ids().is_empty(), "closing the last document stops playback");
        assert!(host.status(id).is_none());
    }

    #[test]
    fn gif_clocks_do_not_carry_across_documents() {
        let gif = |shape: u32| {
            let mut doc = Presentation::default();
            let media = doc.add_media("a.gif", "image/gif", b"GIF89a-not-animated".to_vec()).expect("media");
            let id = ShapeId(shape);
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes.push(Shape {
                id,
                xfrm: Some(Xfrm::new(0.0, 0.0, 80.0, 80.0)),
                kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
                ..Default::default()
            });
            (doc, id)
        };
        let (a, id) = gif(7);
        let (b, _) = gif(7);
        let mut host = MediaHost::new(None);
        let none = HashSet::new();
        host.gifs(1, &a, 0, 10.0, &none);
        assert_eq!(host.gifs.get(&id).map(|c| c.0), Some(10.0));
        host.gifs(1, &a, 0, 12.0, &none);
        assert_eq!(host.gifs.get(&id).map(|c| c.0), Some(10.0), "the same document keeps its clock");
        host.gifs(2, &b, 0, 50.0, &none);
        assert_eq!(host.gifs.get(&id).map(|c| c.0), Some(50.0), "a new document starts its own clock");
        host.set_document(None);
        assert!(host.gifs.is_empty());
    }

    #[test]
    fn a_clip_is_looked_up_on_the_slide_it_was_asked_from() {
        // The PPTX import numbers shapes per slide, so two slides can hold different clips under one id.
        let (mut doc, id, first) = deck(4000, wav_level(0.05, 0.5));
        let other = doc.add_media("two.wav", "audio/wav", wav_level(0.05, 0.25)).expect("media");
        let mut second = (*doc.slides[0]).clone();
        second.shapes.last_mut().expect("shape").kind = ShapeKind::Media(MediaClip { media: other, volume: 1.0, ..Default::default() });
        doc.slides.push(Arc::new(second));
        assert_eq!(find_clip(&doc, id, Some(0)).map(|c| c.media), Some(first.media));
        assert_eq!(find_clip(&doc, id, Some(1)).map(|c| c.media), Some(other), "the second slide's own clip");
        assert_eq!(find_clip(&doc, id, None).map(|c| c.media), Some(first.media), "without a hint: first match");
        assert_eq!(find_clip(&doc, id, Some(9)).map(|c| c.media), Some(first.media), "a slide that doesn't exist");
    }

    #[test]
    fn a_clip_across_slides_stops_where_the_next_slide_reuses_its_id() {
        let (mut doc, id, first) = deck(4000, wav_level(0.05, 0.5));
        let playing = MediaClip { play_across_slides: true, ..first.clone() };
        let mut plain = (*doc.slides[0]).clone();
        plain.shapes.clear();
        doc.slides.push(Arc::new(plain));
        assert!(carries_over(&playing, &doc, id, 1), "a slide without that id");
        // Slide 0 holds the same media under that id, without Play Across Slides: the voice that
        // came from elsewhere goes on (its own clip decides), here and on the next slide.
        assert!(carries_over(&playing, &doc, id, 0), "the same media under that id");
        assert!(!carries_over(&first, &doc, id, 1), "a clip that doesn't play across slides");
        let other = doc.add_media("two.wav", "audio/wav", wav_level(0.05, 0.25)).expect("media");
        let mut reused = (*doc.slides[0]).clone();
        reused.shapes.last_mut().expect("shape").kind = ShapeKind::Media(MediaClip { media: other, volume: 1.0, autoplay: true, ..first.clone() });
        doc.slides.push(Arc::new(reused));
        assert!(!carries_over(&playing, &doc, id, 2), "another clip under that id");
        let mut host = MediaHost::new(None);
        host.play(1, &doc, id, &playing, None, Owner::Show);
        assert_eq!(host.clip(id), Some(&playing), "the voice keeps the clip it was started with");
    }

    /// Two 1×1 frames (black, then white), 100 ms each.
    fn two_frame_gif() -> Vec<u8> {
        let mut b = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
        for pixel in [b"\x44\x01", b"\x4c\x01"] {
            b.extend_from_slice(b"\x21\xf9\x04\x00\x0a\x00\x00\x00");
            b.extend_from_slice(b"\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02");
            b.extend_from_slice(pixel);
            b.push(0);
        }
        b.push(0x3b);
        b
    }

    /// A video whose codec has no decoder (a VP8 WebM, #1237) still plays through the real
    /// insert + play path: its audio track sounds, and the insert said the video won't show.
    #[test]
    fn a_webm_with_an_undecodable_video_codec_still_plays_its_audio() {
        use deckcraft_engine::Session;
        let bytes = include_bytes!("../../media/tests/fixtures/clip-vp8.webm");
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &serde_json::json!({"layout": "blank"}));
        let r = s
            .execute("insert.video", &serde_json::json!({"name": "clip.webm", "data": deckcraft_engine::cmd::base64_encode(bytes)}))
            .expect("insert");
        assert_eq!(r["playable"], true, "the Vorbis track plays: {r}");
        let w = r["warning"].as_str().expect("the insert says the video won't show");
        assert!(w.contains("VP8") && w.contains("only the audio plays"), "{w}");
        let (uid, doc) = s.active().map(|d| (d.uid, d.doc.clone())).expect("document");
        let id = ShapeId(r["id"].as_u64().expect("id") as u32);
        let clip = find_clip(&doc, id, Some(0)).expect("clip");
        let mut host = MediaHost::new(None);
        host.play(uid, &doc, id, &clip, None, Owner::Show);
        assert!(host.player.wait_loaded(key(id), std::time::Duration::from_secs(5)), "decode");
        assert!(host.status(id).is_some_and(|s| s.error.is_none()), "Vorbis decodes");
        let mut buf = vec![0.0f32; 22_050];
        host.player.render(&mut buf, 1, 44_100);
        // The fixture's sine is −21 dB, so a peak near 0.09 means it is sounding.
        let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.04, "the audio track sounds: peak {peak}");
        assert!(host.videos.get(&id).is_some_and(|v| v.feed.is_none()), "VP8 opens no video feed");
        host.tick_clock(0.1);
        host.sync_video_textures(&egui::Context::default());
        assert!(host.texture(id).is_none(), "no VP8 frame exists to show");
    }

    #[test]
    fn grouped_gifs_play_in_slide_space() {
        let mut doc = Presentation::default();
        let media = doc.add_media("a.gif", "image/gif", two_frame_gif()).expect("media");
        let pic = |id: u32, x: f64| Shape {
            id: ShapeId(id),
            xfrm: Some(Xfrm::new(x, 0.0, 10.0, 10.0)),
            kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
            ..Default::default()
        };
        // Child space 0..20 × 0..10 maps onto a 40 × 20 group at (100, 50): scale 2.
        let inner = Shape {
            id: ShapeId(9),
            xfrm: Some(Xfrm::new(10.0, 0.0, 10.0, 10.0)),
            kind: ShapeKind::Group { children: vec![pic(8, 0.0)], child: Xfrm::new(0.0, 0.0, 10.0, 10.0) },
            ..Default::default()
        };
        let group = Shape {
            id: ShapeId(10),
            xfrm: Some(Xfrm::new(100.0, 50.0, 40.0, 20.0)),
            kind: ShapeKind::Group { children: vec![pic(7, 0.0), inner], child: Xfrm::new(0.0, 0.0, 20.0, 10.0) },
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(group);
        let mut host = MediaHost::new(None);
        host.gifs(1, &doc, 0, 10.0, &HashSet::new());
        let gifs = host.gifs(1, &doc, 0, 10.15, &HashSet::new()).into_iter().map(|g| (g.id, g)).collect::<HashMap<_, _>>();
        let a = gifs.get(&ShapeId(7)).expect("grouped GIF plays");
        let b = gifs.get(&ShapeId(8)).expect("GIF in a nested group plays");
        assert_eq!(a.frame, 1, "the clock runs");
        assert_eq!((a.rect.x, a.rect.y, a.rect.w, a.rect.h), (100.0, 50.0, 20.0, 20.0));
        assert_eq!((b.rect.x, b.rect.y, b.rect.w, b.rect.h), (120.0, 50.0, 20.0, 20.0));
    }

    /// Past `MAX_VIDEO_FEEDS` live decoders a video shape plays without a picture, and gets a
    /// decoder again on its next play once one has been freed.
    #[test]
    fn video_decoders_are_capped_and_retried_when_one_frees_up() {
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.mp4", "video/mp4", include_bytes!("../../media/tests/fixtures/clip-h264.mp4").to_vec()).expect("media");
        let clip = MediaClip { media, volume: 0.0, video: true, ..Default::default() };
        let mut host = MediaHost::new(None);
        let live = |h: &MediaHost| h.videos.values().filter(|v| v.feed.is_some()).count();
        for n in 0..=MAX_VIDEO_FEEDS as u32 {
            host.play(1, &doc, ShapeId(5000 + n), &clip, None, Owner::Editor);
        }
        assert_eq!(live(&host), MAX_VIDEO_FEEDS);
        let extra = ShapeId(5000 + MAX_VIDEO_FEEDS as u32);
        assert!(host.videos.get(&extra).is_some_and(|v| v.feed.is_none()), "the shape past the cap has no picture");
        host.stop(ShapeId(5000));
        host.play(1, &doc, extra, &clip, None, Owner::Editor);
        assert!(host.videos.get(&extra).is_some_and(|v| v.feed.is_some()), "a freed decoder is taken on the next play");
        assert_eq!(live(&host), MAX_VIDEO_FEEDS);
    }

    /// Seeking a video that has no decoder (refused at the cap, or reclaimed) retries one without
    /// restarting playback, so its picture follows the seek.
    #[test]
    fn seeking_a_feedless_video_retries_its_decoder() {
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.mp4", "video/mp4", include_bytes!("../../media/tests/fixtures/clip-h264.mp4").to_vec()).expect("media");
        let clip = MediaClip { media, volume: 0.0, video: true, ..Default::default() };
        let mut host = MediaHost::new(None);
        for n in 0..=MAX_VIDEO_FEEDS as u32 {
            host.play(1, &doc, ShapeId(7000 + n), &clip, None, Owner::Editor);
        }
        let extra = ShapeId(7000 + MAX_VIDEO_FEEDS as u32);
        assert!(host.videos.get(&extra).is_some_and(|v| v.feed.is_none()));
        // Still at the cap: a seek does not exceed it.
        host.seek(1, &doc, extra, &clip, 0.0, Owner::Editor);
        assert!(host.videos.get(&extra).is_some_and(|v| v.feed.is_none()));
        host.stop(ShapeId(7000));
        host.seek(1, &doc, extra, &clip, 0.0, Owner::Editor);
        assert!(host.videos.get(&extra).is_some_and(|v| v.feed.is_some()), "the seek got a decoder");
        assert_eq!(host.videos.values().filter(|v| v.feed.is_some()).count(), MAX_VIDEO_FEEDS);
    }
}
