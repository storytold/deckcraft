//! Media playback in the UI host: the [`deckcraft_media::Player`] (audio out + clocks), video
//! feeds and their textures, the editor's media control bar, and the engine's `media.*` requests.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::ui::primitives::{CachedTexture, Revision, Serials, TextureStore, TextureStoreOptions};
use deckcraft_engine::{MediaStatus, Session};
use deckcraft_geom::{Affine, Point, Xfrm};
use deckcraft_media::{AudioOut, ClipParams, Frame, PlayState, Player, VideoFeed, VoiceSpec, VoiceStatus};
use deckcraft_model::style::{PictureAdjust, PictureMode};
use deckcraft_model::{MediaClip, Presentation, Shape, ShapeId, ShapeKind, SlideId};
use egui::{Color32, CornerRadius, Pos2, Rect, pos2, vec2};

/// Video shapes that get a decoder at once; more play their sound without a picture.
const MAX_VIDEO_FEEDS: usize = 16;

/// Who started a voice: the editor's control bar stops when you leave the slide, the slide show
/// manages its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Editor,
    Show,
}

struct Video {
    feed: Option<VideoFeed>,
    frame: Option<Arc<Frame>>,
    tex: Option<CachedTexture>,
    adjust: PictureAdjust,
    applied: Option<PictureAdjust>,
}

/// A voice started for one shape in one presentation.
struct Owned {
    owner: Owner,
    clip: MediaClip,
    /// Address of the source bytes this voice was started with.
    source: usize,
    /// The slide the voice was started on, when known.
    slide: Option<SlideId>,
}

/// A probed duration. `source` keeps that allocation alive so a later buffer cannot reuse the
/// address and inherit this length.
struct Probed {
    source: Arc<Vec<u8>>,
    duration: f64,
}

type VoiceKey = (u64, ShapeId);

pub struct MediaHost {
    serials: Serials,
    player: Player,
    /// Primary presentation used by legacy lookups; runtime callers pass their document uid.
    doc: Option<u64>,
    owners: HashMap<VoiceKey, Owned>,
    videos: HashMap<VoiceKey, Video>,
    /// Probed durations keyed by the source allocation (media imported without a length).
    durations: HashMap<usize, Probed>,
    /// Animated GIF clocks per document: when each started and, while paused, the time it holds.
    gifs: HashMap<VoiceKey, (f64, Option<f64>)>,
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
/// enclosing group's slide-space xfrm and child space; `group_hidden` is true when an enclosing
/// group is hidden, so its members stay hidden like the renderer keeps them (`placed::place`
/// returns nothing below a hidden shape). Hidden shapes themselves are skipped for the same
/// reason: an editor Cameo tray or a show overlay built from this list must not show a frame
/// the slide does not draw.
pub(crate) fn collect_pictures<'a>(
    shapes: &'a [Shape],
    group: Option<(Xfrm, Xfrm)>,
    group_hidden: bool,
    depth: usize,
    out: &mut Vec<(&'a Shape, Xfrm)>,
) {
    if depth > 32 {
        return;
    }
    for sh in shapes {
        let hidden = group_hidden || sh.hidden;
        let Some(x) = sh.xfrm else { continue };
        let x = match group {
            Some((gx, ch)) => deckcraft_engine::cmd::arrange::child_to_parent(&gx, &ch, &x),
            None => x,
        };
        match &sh.kind {
            ShapeKind::Picture { .. } if !hidden => out.push((sh, x)),
            ShapeKind::Group { children, child } => collect_pictures(children, Some((x, *child)), hidden, depth + 1, out),
            _ => {}
        }
    }
}

impl Default for MediaHost {
    fn default() -> Self {
        MediaHost::new(None)
    }
}

fn key(doc_uid: u64, id: ShapeId) -> u128 {
    (u128::from(doc_uid) << 32) | u128::from(id.0)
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
        }
    }

    /// Bind playback to the open presentation. `None` (nothing open) stops every voice. Switching
    /// to a different document stops the previous one's voices and GIF clocks, so a shape id that
    /// exists in both decks cannot keep the old clip.
    pub fn set_document(&mut self, uid: Option<u64>) {
        let Some(uid) = uid else {
            self.retain_documents(&[]);
            self.doc = None;
            return;
        };
        if self.doc == Some(uid) {
            return;
        }
        self.retain_documents(&[uid]);
        self.doc = Some(uid);
    }

    /// Keep voices, videos and GIF clocks only for the listed open documents.
    pub fn retain_documents(&mut self, docs: &[u64]) {
        let gone: Vec<VoiceKey> = self
            .owners
            .keys()
            .filter(|(doc, _)| !docs.contains(doc))
            .copied()
            .chain(self.videos.keys().filter(|(doc, _)| !docs.contains(doc)).copied())
            .collect();
        for (doc, id) in gone {
            self.stop_for(doc, id);
        }
        self.videos.retain(|(doc, _), _| docs.contains(doc));
        self.gifs.retain(|(doc, _), _| docs.contains(doc));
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
        let Some(slide) = doc.slides.get(index) else { return vec![] };
        let mut pictures = vec![];
        collect_pictures(&slide.shapes, None, false, 0, &mut pictures);
        let mut out = vec![];
        for (sh, rect) in pictures {
            let ShapeKind::Picture { fill } = &sh.kind else { continue };
            let Some(item) = doc.media(fill.media).filter(|m| m.data.starts_with(b"GIF8")) else { continue };
            let p = paused.contains(&sh.id);
            let c = self.gifs.entry((doc_uid, sh.id)).or_insert((now, None));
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

    fn primary_key(&self, id: ShapeId) -> Option<VoiceKey> {
        self.doc
            .filter(|doc| self.owners.contains_key(&(*doc, id)) || self.videos.contains_key(&(*doc, id)))
            .map(|doc| (doc, id))
            .or_else(|| self.owners.keys().chain(self.videos.keys()).find(|(_, sid)| *sid == id).copied())
    }

    pub fn status(&self, id: ShapeId) -> Option<VoiceStatus> {
        self.primary_key(id).and_then(|(doc, _)| self.status_in(doc, id))
    }

    pub fn status_in(&self, doc_uid: u64, id: ShapeId) -> Option<VoiceStatus> {
        self.player.status(key(doc_uid, id))
    }

    /// Playing or loading (not paused / ended).
    pub fn is_playing(&self, id: ShapeId) -> bool {
        self.status(id).is_some_and(|s| matches!(s.state, PlayState::Playing | PlayState::Loading))
    }

    pub fn is_playing_in(&self, doc_uid: u64, id: ShapeId) -> bool {
        self.status_in(doc_uid, id).is_some_and(|s| matches!(s.state, PlayState::Playing | PlayState::Loading))
    }

    pub fn owner(&self, id: ShapeId) -> Option<Owner> {
        self.primary_key(id).and_then(|(doc, _)| self.owner_in(doc, id))
    }

    pub fn owner_in(&self, doc_uid: u64, id: ShapeId) -> Option<Owner> {
        self.owners.get(&(doc_uid, id)).map(|o| o.owner)
    }

    /// The clip voice `id` was started with.
    pub fn clip(&self, id: ShapeId) -> Option<&MediaClip> {
        self.primary_key(id).and_then(|(doc, _)| self.clip_in(doc, id))
    }

    pub fn clip_in(&self, doc_uid: u64, id: ShapeId) -> Option<&MediaClip> {
        self.owners.get(&(doc_uid, id)).map(|o| &o.clip)
    }

    /// Shapes with a voice (playing, paused or ended).
    pub fn ids(&self) -> Vec<ShapeId> {
        let mut ids: Vec<ShapeId> = self.owners.keys().map(|(_, id)| *id).collect();
        ids.sort_by_key(|id| id.0);
        ids.dedup();
        ids
    }

    pub fn ids_in(&self, doc_uid: u64) -> Vec<ShapeId> {
        self.owners.keys().filter(|(doc, _)| *doc == doc_uid).map(|(_, id)| *id).collect()
    }

    pub fn any_active(&self) -> bool {
        !self.owners.is_empty()
    }

    /// Start (or resume) shape `id` of presentation `doc_uid` from `from` seconds.
    pub fn play(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, from: Option<f64>, owner: Owner) {
        let vk = (doc_uid, id);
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
        let source_changed = self.owners.get(&vk).is_some_and(|o| o.source != media_key);
        // A shape whose feed could not be had (the cap, a decode error) tries again on each play.
        let feedless = self.videos.get(&vk).is_some_and(|v| v.feed.is_none());
        if clip.video && (source_changed || feedless || !self.videos.contains_key(&vk)) {
            let feed = self.new_feed(doc_uid, id, &bytes);
            self.videos.insert(vk, Video { feed, frame: None, tex: None, adjust: PictureAdjust::default(), applied: None });
        } else if !clip.video {
            self.videos.remove(&vk);
        }
        self.player.play(key(doc_uid, id), media_key as u64, &bytes, spec, from);
        self.owners.insert(vk, Owned { owner, clip: clip.clone(), source: media_key, slide: None });
    }

    /// A decoder for the video of shape `id`, within the cap on live decoders; `None` past it or
    /// when the video cannot be decoded (the shape then plays its sound only).
    fn new_feed(&mut self, doc_uid: u64, id: ShapeId, bytes: &Arc<Vec<u8>>) -> Option<VideoFeed> {
        let vk = (doc_uid, id);
        // One decoder and frame queue per video shape: past the cap a shape plays its sound only.
        let mut live = self.videos.iter().filter(|(vid, v)| **vid != vk && v.feed.is_some()).count();
        if live >= MAX_VIDEO_FEEDS {
            // Videos that have ended no longer need their decoder: free it and keep the last
            // picture (a replay makes a new feed).
            for (vid, v) in self.videos.iter_mut() {
                if *vid != vk && v.feed.is_some() && self.player.status(key(vid.0, vid.1)).is_some_and(|s| s.state == PlayState::Ended) {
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
        if let Some((doc, _)) = self.primary_key(id) {
            self.pause_in(doc, id);
        }
    }

    pub fn pause_in(&mut self, doc_uid: u64, id: ShapeId) {
        self.player.pause(key(doc_uid, id));
    }

    /// Record which slide a running voice belongs to.
    pub fn mark_voice_slide(&mut self, id: ShapeId, slide: SlideId) {
        for ((_, sid), owned) in &mut self.owners {
            if *sid == id {
                owned.slide = Some(slide);
            }
        }
    }

    pub fn mark_voice_slide_in(&mut self, doc_uid: u64, id: ShapeId, slide: SlideId) {
        if let Some(owned) = self.owners.get_mut(&(doc_uid, id)) {
            owned.slide = Some(slide);
        }
    }

    /// Whether a running voice belongs to `slide` (unknown origins remain compatible).
    pub fn voice_on_slide(&self, id: ShapeId, slide: Option<SlideId>) -> bool {
        self.primary_key(id).is_none_or(|(doc, _)| self.voice_on_slide_in(doc, id, slide))
    }

    /// Whether the Editor voice for `id` is still playing the same media source as `clip`.
    pub fn editor_clip_matches(&self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip) -> bool {
        self.owners.get(&(doc_uid, id)).is_some_and(|o| o.owner == Owner::Editor && o.clip.media == clip.media)
            && self.same_source(doc_uid, doc, id, clip)
    }

    pub fn voice_on_slide_in(&self, doc_uid: u64, id: ShapeId, slide: Option<SlideId>) -> bool {
        self.owners.get(&(doc_uid, id)).is_none_or(|owned| owned.slide.is_none() || owned.slide == slide)
    }

    fn same_source(&self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip) -> bool {
        doc.media(clip.media).is_some_and(|item| self.owners.get(&(doc_uid, id)).is_some_and(|o| o.source == Arc::as_ptr(&item.data) as usize))
    }

    pub fn toggle(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, owner: Owner) {
        if self.is_playing_in(doc_uid, id) && self.same_source(doc_uid, doc, id, clip) {
            self.pause_in(doc_uid, id);
        } else {
            self.play(doc_uid, doc, id, clip, None, owner);
        }
    }

    pub fn stop(&mut self, id: ShapeId) {
        let keys: Vec<VoiceKey> = self.owners.keys().copied().chain(self.videos.keys().copied()).filter(|(_, sid)| *sid == id).collect();
        for (doc, sid) in keys {
            self.stop_for(doc, sid);
        }
    }

    pub fn stop_in(&mut self, doc_uid: u64, id: ShapeId) {
        self.stop_for(doc_uid, id);
    }

    fn stop_for(&mut self, doc_uid: u64, id: ShapeId) {
        let vk = (doc_uid, id);
        self.player.stop(key(doc_uid, id));
        self.owners.remove(&vk);
        self.videos.remove(&vk);
    }

    pub fn stop_owned(&mut self, owner: Owner) {
        let keys: Vec<VoiceKey> = self.owners.iter().filter(|(_, o)| o.owner == owner).map(|(key, _)| *key).collect();
        for (doc, id) in keys {
            self.stop_for(doc, id);
        }
    }

    pub fn stop_owned_in(&mut self, doc_uid: u64, owner: Owner) {
        let keys: Vec<VoiceKey> = self.owners.iter().filter(|((doc, _), o)| *doc == doc_uid && o.owner == owner).map(|(key, _)| *key).collect();
        for (doc, id) in keys {
            self.stop_for(doc, id);
        }
    }

    /// Move to `t` seconds; a shape that isn't playing, or whose clip changed, is cued there, paused.
    pub fn seek(&mut self, doc_uid: u64, doc: &Presentation, id: ShapeId, clip: &MediaClip, t: f64, owner: Owner) {
        let vk = (doc_uid, id);
        if self.status_in(doc_uid, id).is_none() || !self.same_source(doc_uid, doc, id, clip) {
            self.play(doc_uid, doc, id, clip, Some(t), owner);
            self.pause_in(doc_uid, id);
        }
        // A video whose decoder was reclaimed (or refused at the cap) tries for one again, so its picture follows the seek.
        if clip.video && self.videos.get(&vk).is_some_and(|v| v.feed.is_none()) {
            let bytes = doc.media(clip.media).map(|m| m.data.clone());
            if let Some(feed) = bytes.and_then(|b| self.new_feed(doc_uid, id, &b))
                && let Some(v) = self.videos.get_mut(&vk)
            {
                v.feed = Some(feed);
            }
        }
        self.player.seek(key(doc_uid, id), t);
    }

    /// The current video frame of shape `id`, once one has decoded.
    pub fn texture(&self, id: ShapeId) -> Option<CachedTexture> {
        self.primary_key(id).and_then(|(doc, _)| self.texture_in(doc, id))
    }

    pub fn texture_in(&self, doc_uid: u64, id: ShapeId) -> Option<CachedTexture> {
        self.videos.get(&(doc_uid, id)).and_then(|v| v.tex)
    }

    /// Run the media clocks, apply loop/rewind and report state to the engine. Called from
    /// `logic` on every call (including hidden logic), with monotonic seconds, so playback does
    /// not depend on a painted frame. Returns whether anything is playing.
    pub fn tick_clock(&mut self, now: f64, session: &mut Session) -> bool {
        self.player.tick(now);
        let mut ended = vec![];
        for (vk, owned) in &self.owners {
            if let Some(st) = self.player.status(key(vk.0, vk.1))
                && st.state == PlayState::Ended
                && owned.clip.rewind
            {
                ended.push(*vk);
            }
        }
        // Rewind after playing: back to the poster.
        for (doc, id) in ended {
            self.stop_for(doc, id);
        }
        let active_uid = session.active().map(|d| d.uid);
        let active_slide = session.active().and_then(|d| d.doc.slides.get(d.selection.slide).map(|s| s.id));
        session.media_status = if let Some(active_uid) = active_uid {
            self.owners
                .iter()
                .filter(|((doc, _), _)| *doc == active_uid)
                .filter(|(_, owned)| owned.slide.is_none_or(|s| Some(s) == active_slide))
                .filter_map(|((doc, id), owned)| {
                    self.player.status(key(*doc, *id)).map(|s| {
                        (
                            *id,
                            MediaStatus {
                                state: s.state.name().into(),
                                position_ms: (s.position.max(0.0) * 1000.0).round() as u64,
                                duration_ms: (s.duration.max(0.0) * 1000.0).round() as u64,
                                error: s.error,
                                media: Some(owned.clip.media),
                            },
                        )
                    })
                })
                .collect()
        } else {
            std::collections::HashMap::new()
        };
        self.owners.keys().any(|(doc, id)| self.is_playing_in(*doc, *id))
    }

    /// Refresh each video's picture colour adjustments from the open documents so changed
    /// `PictureFill::adjust` settings re-upload the decoded frames on the next texture sync.
    pub fn refresh_video_adjustments(&mut self, session: &Session) {
        for (doc_uid, id) in self.videos.keys().copied().collect::<Vec<_>>() {
            let slide_id = self.owners.get(&(doc_uid, id)).and_then(|owned| owned.slide);
            let adjust = session
                .documents()
                .iter()
                .find(|d| d.uid == doc_uid)
                .and_then(|d| {
                    let index = slide_id.and_then(|sid| d.doc.slides.iter().position(|slide| slide.id == sid)).unwrap_or(d.selection.slide);
                    d.doc.slides.get(index).and_then(|s| s.shape(id)).or_else(|| d.doc.slides.iter().find_map(|s| s.shape(id)))
                })
                .and_then(|shape| match &shape.kind {
                    ShapeKind::Picture { fill } => Some(fill.adjust.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            if let Some(v) = self.videos.get_mut(&(doc_uid, id)) {
                v.adjust = adjust;
            }
        }
    }

    /// Upload due video frames for the pass that is about to draw them. Called only from the real
    /// UI phase: a hidden window accumulates no texture uploads and catches up when it appears.
    pub fn sync_video_textures(&mut self, ctx: &egui::Context) {
        let store = TextureStore::<u128>::in_context(ctx, "deckcraft.media-frames", TextureStoreOptions::frames());
        for ((doc, id), v) in &mut self.videos {
            let Some(st) = self.player.status(key(*doc, *id)) else { continue };
            let next = v.feed.as_mut().and_then(|feed| feed.frame_at(st.position)).or_else(|| v.frame.clone());
            let Some(f) = next else { continue };
            let frame_changed = v.frame.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &f));
            let adjust_changed = v.applied.as_ref() != Some(&v.adjust);
            if frame_changed || adjust_changed {
                let mut rgba = f.rgba.clone();
                deckcraft_render::adjust_rgba(&mut rgba, f.width, f.height, &v.adjust);
                let img = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &rgba);
                v.tex = Some(store.put(ctx, key(*doc, *id), Revision::new(self.serials.mint()), img));
                v.frame = Some(f);
                v.applied = Some(v.adjust.clone());
            }
        }
        let live: HashSet<u128> = self.videos.keys().map(|(doc, id)| key(*doc, *id)).collect();
        store.retain(ctx, |id| live.contains(id));
    }

    /// Carry out a `media.*` request from the engine for presentation `doc_uid`.
    /// `slide` is the slide the request comes from: shape ids are only unique per slide.
    pub fn request(&mut self, doc_uid: u64, doc: &Presentation, slide: usize, action: &str, (id, ms): (ShapeId, Option<u64>), owner: Owner) -> bool {
        let Some(clip) = clip_on(doc, slide, id) else { return false };
        let Some(slide_id) = doc.slides.get(slide).map(|s| s.id) else { return false };
        let vk = (doc_uid, id);
        let live = self.owners.get(&vk);
        let live_matches = live.is_some_and(|owned| owned.clip.media == clip.media);
        let retire_editor = live.is_some_and(|owned| {
            owned.owner == Owner::Editor && owner == Owner::Editor && (owned.clip.media != clip.media || owned.slide.is_some_and(|s| s != slide_id))
        });
        let reject = live.is_some_and(|owned| {
            (owned.clip.media != clip.media || owned.slide.is_some_and(|s| s != slide_id) || owned.owner == Owner::Show && owner == Owner::Editor)
                && !retire_editor
        });
        if retire_editor {
            self.stop_in(doc_uid, id);
        }
        if reject {
            return false;
        }
        let t = ms.map(|v| v as f64 / 1000.0);
        match action {
            "play" => {
                self.play(doc_uid, doc, id, &clip, t, owner);
                self.mark_voice_slide_in(doc_uid, id, slide_id);
                true
            }
            "pause" => {
                if live_matches {
                    self.pause_in(doc_uid, id);
                }
                true
            }
            "toggle" => {
                self.toggle(doc_uid, doc, id, &clip, owner);
                self.mark_voice_slide_in(doc_uid, id, slide_id);
                true
            }
            "stop" => {
                if live_matches {
                    self.stop_in(doc_uid, id);
                }
                true
            }
            "seek" => {
                self.seek(doc_uid, doc, id, &clip, t.unwrap_or(0.0), owner);
                self.mark_voice_slide_in(doc_uid, id, slide_id);
                true
            }
            _ => false,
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

/// The ordinary media clip (never a recorded Cameo) of shape `id` on slide `index`.
pub fn media_shape_clip_on(doc: &Presentation, index: usize, id: ShapeId) -> Option<MediaClip> {
    doc.slides.get(index).and_then(|s| s.shape(id)).and_then(|sh| match &sh.kind {
        ShapeKind::Media(m) => Some(m.clone()),
        _ => None,
    })
}

fn walk_clip(shapes: &[deckcraft_model::Shape], id: ShapeId) -> Option<MediaClip> {
    shapes.iter().find_map(|s| match &s.kind {
        ShapeKind::Media(m) if s.id == id => Some(m.clone()),
        ShapeKind::Picture { .. } if s.id == id => cameo_clip(s),
        ShapeKind::Group { children, .. } => walk_clip(children, id),
        _ => None,
    })
}

/// Whether a click on a clip starts it. A media shape always can be clicked; a recorded Cameo
/// keeps the picture's click (advance, a link, a trigger) unless it is waiting for a click — its
/// `autoplay` is off — in which case the click plays its recording.
pub fn click_plays(cameo: bool, clip: &MediaClip) -> bool {
    !cameo || !clip.autoplay
}

/// Whether `id` on slide `index` is a recorded Cameo rather than a media shape. Its clip plays,
/// but it keeps the picture's interactions: a click on it still advances the show, and it has no
/// media bar of its own (PowerPoint plays it as the picture it is).
pub fn is_recorded_cameo(doc: &Presentation, index: usize, id: ShapeId) -> bool {
    doc.slides.get(index).and_then(|s| s.shape(id)).is_some_and(|sh| cameo_clip(sh).is_some())
}

/// The clip a recorded Cameo plays: the recording in the picture's frame, started when the slide
/// appears, cropped as the picture is and silent (the recorder writes no audio track). `None` for
/// a live Cameo (there is nothing recorded to play) and for an ordinary picture.
pub fn cameo_clip(shape: &Shape) -> Option<MediaClip> {
    let ShapeKind::Picture { fill } = &shape.kind else { return None };
    let cameo = shape.cameo.as_ref()?;
    let media = cameo.recorded?;
    let mut clip = cameo.playback.clone().unwrap_or_default();
    clip.media = media;
    clip.video = true;
    clip.crop = fill.crop;
    clip.autoplay = cameo.autoplay;
    // The length `show.cameo` accepted, so the show stops where the command said it would.
    clip.duration_ms = cameo.duration_ms.unwrap_or(0);
    // A take this app recorded has no audio track (silent); an imported Cameo keeps its level.
    clip.volume = cameo.volume.unwrap_or_else(|| cameo.playback.as_ref().map_or(0.0, |clip| clip.volume));
    Some(clip)
}

/// Whether the voice `id`, playing `clip` (the clip it was started with), keeps playing on slide
/// `to`: the clip plays across slides and `to` doesn't hold another clip under the same id.
pub fn carries_over(clip: &MediaClip, doc: &Presentation, id: ShapeId, to: usize) -> bool {
    clip.play_across_slides && clip_on(doc, to, id).is_none_or(|c| c.media == clip.media)
}

/// A media shape or recorded Cameo on a slide, with its slide-space placement and clip.
#[derive(Clone, Debug)]
pub struct SlideMedia {
    /// The shape id.
    pub id: ShapeId,
    /// The shape's frame in slide points: the box the group chain draws it in, for ordinary
    /// videos whose player paints an axis-aligned frame. The shape's own turn and flips are kept;
    /// a group's turn shows up through the mapped corners.
    pub xfrm: Xfrm,
    /// The full shape-local → slide-space affine through every enclosing group. A shape rotated
    /// inside a nonuniformly scaled group cannot be represented by `xfrm` alone, so a recorded
    /// Cameo paints and masks through this composition instead.
    pub affine: Affine,
    /// The shape's own local size in points, for its Camera Shape geometry and crop.
    pub local: (f64, f64),
    /// Whether the shape sits inside a group. The poster renderer rebuilds a grouped shape's
    /// geometry at its effective size (`Renderer::scaled_geometry`), but keeps a top-level shape's
    /// local outline (`placed::text_space`'s `depth == 0` path), so playback has to know which.
    pub grouped: bool,
    /// The clip this shape plays (the recorded take for a recorded Cameo).
    pub clip: MediaClip,
}

/// Media shapes directly on slide `index`, and recorded Cameos (a picture whose recorded clip
/// plays in its frame). Hidden recorded Cameos, including ones inside a hidden group, stay out of
/// the list so their frame is not painted over the base slide.
pub fn slide_media(doc: &Presentation, index: usize) -> Vec<SlideMedia> {
    let Some(s) = doc.slides.get(index) else { return vec![] };
    let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, s);
    let mut out = Vec::new();
    collect_media(&s.shapes, None, Affine::IDENTITY, false, ctx.as_ref(), &mut out);
    out
}

/// A shape's frame in slide points: the box its group chain draws it in, for ordinary videos
/// whose player paints an axis-aligned frame. The shape's own turn and flips are kept; a group's
/// turn shows up through the mapped corners.
fn map_xfrm(parent: Affine, x: Xfrm) -> Xfrm {
    let r = parent.transform_rect_bbox(deckcraft_geom::Rect::new(x.x, x.y, x.x + x.w, x.y + x.h));
    Xfrm { x: r.x0, y: r.y0, w: r.width(), h: r.height(), rot: x.rot, flip_h: x.flip_h, flip_v: x.flip_v }
}

/// Media shapes and recorded Cameos at any nesting depth, in paint order, with the group chain's
/// composed transform applied: a grouped Cameo still enters with its slide, takes its click
/// where it is topmost, and paints in the box the group draws — including a parent group's turn
/// and flips, which the live-camera path composes the same way.
fn collect_media(
    shapes: &[Shape],
    group: Option<(Xfrm, Xfrm)>,
    parent: Affine,
    group_hidden: bool,
    ctx: Option<&deckcraft_model::resolve::Ctx>,
    out: &mut Vec<SlideMedia>,
) {
    if out.len() >= 10_000 {
        return;
    }
    for sh in shapes {
        let hidden = group_hidden || sh.hidden;
        match &sh.kind {
            ShapeKind::Group { children, child } => {
                let gx = sh.xfrm.or_else(|| ctx.map(|c| deckcraft_model::resolve::xfrm(c, sh))).unwrap_or_default();
                let placed = match group {
                    Some((pg, pch)) => deckcraft_engine::cmd::arrange::child_to_parent(&pg, &pch, &gx),
                    None => gx,
                };
                let ch = deckcraft_geom::Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                let base = parent * deckcraft_geom::group_child_affine(&gx, ch);
                collect_media(children, Some((placed, *child)), base, hidden, ctx, out);
            }
            ShapeKind::Media(m) => {
                // A direct hidden media shape keeps its base behavior (it can still play its
                // sound), while a media shape inside a hidden group is not collected.
                if !group_hidden && let Some(x) = sh.xfrm {
                    out.push(SlideMedia {
                        id: sh.id,
                        xfrm: map_xfrm(parent, x),
                        affine: parent * x.affine(),
                        local: (x.w, x.h),
                        grouped: group.is_some(),
                        clip: m.clone(),
                    });
                }
            }
            ShapeKind::Picture { .. } if !hidden => {
                let xfrm = sh.xfrm.or_else(|| ctx.map(|c| deckcraft_model::resolve::xfrm(c, sh)));
                if let Some(x) = xfrm
                    && let Some(c) = cameo_clip(sh)
                {
                    let placed = match group {
                        Some((gx, ch)) => deckcraft_engine::cmd::arrange::child_to_parent(&gx, &ch, &x),
                        None => x,
                    };
                    out.push(SlideMedia {
                        id: sh.id,
                        xfrm: placed,
                        affine: parent * x.affine(),
                        local: (x.w, x.h),
                        grouped: group.is_some(),
                        clip: c,
                    });
                }
            }
            _ => {}
        }
    }
}

/// The part of a video frame a picture crop (left, top, right, bottom fractions) leaves visible.
/// The bounds are the poster's `crop_dest` fractions without a one-percent minimum: a narrow
/// positive crop window (say left 0.5 and right 0.495) keeps its own width.
fn crop_uv(crop: [f64; 4]) -> Rect {
    let [l, t, r, b] = crop.map(|v| if v.is_finite() { v.clamp(0.0, 0.99) as f32 } else { 0.0 });
    let (w, h) = ((1.0 - l - r).max(1e-6), (1.0 - t - b).max(1e-6));
    Rect::from_min_max(pos2(l, t), pos2(l + w, t + h))
}

/// Draw the playing video frame of `id` into `rect`: letterboxed to the frame's aspect, or, when
/// the video is cropped, the cropped part stretched over the whole box as PowerPoint shows it.
pub fn paint_frame(shapes: &mut Vec<egui::Shape>, host: &MediaHost, doc_uid: u64, id: ShapeId, rect: Rect, crop: [f64; 4]) -> bool {
    let Some(tex) = host.texture_in(doc_uid, id) else { return false };
    shapes.push(egui::Shape::rect_filled(rect, CornerRadius::ZERO, Color32::BLACK));
    if crop.iter().any(|v| *v > 0.0) {
        let uv = tex.uv();
        let crop = crop_uv(crop);
        let uv = Rect::from_min_max(uv.min + crop.min.to_vec2() * uv.size(), uv.min + crop.max.to_vec2() * uv.size());
        shapes.push(egui::Shape::image(tex.id, rect, uv, Color32::WHITE));
        return true;
    }
    let (w, h) = (tex.size.width, tex.size.height);
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let k = (rect.width() / w).min(rect.height() / h);
    let r = Rect::from_center_size(rect.center(), vec2(w * k, h * k));
    shapes.push(egui::Shape::image(tex.id, r, tex.uv(), Color32::WHITE));
    true
}

/// A recorded Cameo's screen placement: its local points (0..w, 0..h) map through `screen`, so
/// the full group affine (including a nonuniform scale applied after a child's turn) is kept.
#[derive(Clone, Copy, Debug)]
pub struct CameoPlacement {
    /// Shape-local points → screen points (the composed placement including the view transform
    /// and the shape's animation).
    pub screen: Affine,
    /// The Camera Shape's own local size in points.
    pub size: (f64, f64),
    /// The shape-local → slide-point affine through the group chain and animation when the shape
    /// is inside a group (`None` for a top-level shape). The outline is rebuilt at its effective
    /// size like the poster renderer's `Renderer::scaled_geometry` only for a grouped shape: the
    /// screen transform also carries the view's zoom and the shape's animation, which the poster
    /// renderer does not use to rebuild a top-level shape's local geometry.
    pub slide: Option<Affine>,
}

impl CameoPlacement {
    /// The screen-space bounding box of the local rectangle `0..w × 0..h`.
    pub fn screen_rect(&self) -> Rect {
        let (w, h) = self.size;
        let corners = [Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)];
        let p = |point: Point| {
            let q = self.screen * point;
            pos2(q.x as f32, q.y as f32)
        };
        Rect::from_points(&corners.map(p))
    }
}

/// Compose a shape's slide-space affine with its animation state: scale and rotate about the
/// shape's local centre, then the slide-space offset, matching the renderer's
/// `translate(offset) * affine * around`.
pub fn animated_affine(affine: Affine, local: (f64, f64), state: &deckcraft_render::ShapeState) -> Affine {
    if state.scale == (1.0, 1.0) && state.rotate == 0.0 && state.offset == deckcraft_geom::Vec2::ZERO {
        return affine;
    }
    let centre = Point::new(local.0 / 2.0, local.1 / 2.0);
    Affine::translate(state.offset)
        * affine
        * Affine::translate(centre.to_vec2())
        * Affine::rotate(state.rotate.to_radians())
        * Affine::scale_non_uniform(state.scale.0, state.scale.1)
        * Affine::translate(-centre.to_vec2())
}

/// Draw the playing clip of shape `id`: a media shape's video into `rect` as [`paint_frame`]
/// does, or a recorded Cameo's clip filling its Camera Shape through `cameo`, so a round,
/// concave or holed Cameo keeps its outline while its recording plays and its crop still applies.
#[allow(clippy::too_many_arguments)]
pub fn paint_clip_clipped(
    shapes: &mut Vec<egui::Shape>,
    host: &MediaHost,
    doc: &Presentation,
    slide: usize,
    id: ShapeId,
    placed: (u64, Xfrm, Rect, Option<CameoPlacement>),
    clip: &MediaClip,
    reveal: Option<[f64; 4]>,
) -> bool {
    let (doc_uid, _placement, rect, cameo) = placed;
    let shape = doc.slides.get(slide).and_then(|s| s.shape(id)).filter(|sh| cameo_clip(sh).is_some_and(|c| c.media == clip.media));
    let Some(shape) = shape else { return paint_frame(shapes, host, doc_uid, id, rect, clip.crop) };
    let Some(tex) = host.texture_in(doc_uid, id) else { return false };
    let Some(cameo) = cameo else { return paint_frame(shapes, host, doc_uid, id, rect, clip.crop) };
    let mesh = recorded_clip_mesh(shape, cameo, tex.id, tex.uv(), clip.crop, reveal);
    if mesh.is_empty() {
        return false;
    }
    shapes.push(egui::Shape::mesh(mesh));
    true
}

/// The screen-space mesh of a recorded Cameo's playing frame: the Camera Shape's filled geometry
/// (including concave outlines and holes) mapped through the composed placement and the picture's
/// crop, with the atlas region applied to the local UVs. The picture occupies the shape box inset
/// by its `fill_rect` and cropped exactly as the poster renderer draws it (`paint::picture` +
/// `crop_dest`), so playback covers the same region as the poster.
fn recorded_clip_mesh(
    shape: &Shape,
    placement: CameoPlacement,
    tex: egui::TextureId,
    region: Rect,
    crop: [f64; 4],
    reveal: Option<[f64; 4]>,
) -> egui::Mesh {
    let alpha = match &shape.kind {
        ShapeKind::Picture { fill } => fill.alpha.unwrap_or(1.0),
        _ => 1.0,
    };
    let fill_rect = match &shape.kind {
        ShapeKind::Picture { fill } => match &fill.mode {
            PictureMode::Stretch { fill_rect } => *fill_rect,
            PictureMode::Tile { .. } => [0.0; 4],
        },
        _ => [0.0; 4],
    };
    let tint = Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (w, h) = (placement.size.0.max(1e-6), placement.size.1.max(1e-6));
    let to_screen = |p: Point| {
        let q = placement.screen * p;
        pos2(q.x as f32, q.y as f32)
    };
    // Build the outline at its effective size on the slide, as the poster renderer does
    // (`Renderer::scaled_geometry`): a nonuniformly stretched group scales the Camera Shape's
    // box, and its rounded corners must stay round instead of becoming ellipses. The geometry is
    // then mapped back to shape-local space so the full placement affine and UVs stay unchanged.
    let (gw, gh, local) = effective_geometry(placement);
    let to_screen_geometry = |p: Point| to_screen(local * p);
    // The soft edge radius is in the shape's own points, so it scales with the shape's placement,
    // not with the effective size the outline was built at.
    let unit = (to_screen(Point::new(1.0, 0.0)) - to_screen(Point::new(0.0, 0.0))).length();
    // The poster insets the shape box by `fill_rect` (`paint::picture`) and then crops the inner
    // rectangle with `crop_dest` (which handles negative crops as padding). The texture maps
    // across `dest` and the mesh is clipped to it, so the playing frame occupies the poster's box.
    let [fl, ft, fr, fb] = fill_rect.map(|v| if v.is_finite() { v } else { 0.0 });
    let inner = deckcraft_geom::Rect::new(fl * w, ft * h, w - fr * w, h - fb * h);
    let dest = deckcraft_render::crop_dest(inner, crop);
    let (dw, dh) = (dest.width().max(1e-6), dest.height().max(1e-6));
    let uv_at = |p: Point| {
        let u = ((p.x - dest.x0) / dw) as f32;
        let v = ((p.y - dest.y0) / dh) as f32;
        pos2(region.min.x + u * region.width(), region.min.y + v * region.height())
    };
    let uv_geometry = |p: Point| uv_at(local * p);
    let mesh = crate::camera::cameo_mesh_with(shape, gw, gh, tex, tint, &to_screen_geometry, &uv_geometry);
    let quad = [
        to_screen(Point::new(dest.x0, dest.y0)),
        to_screen(Point::new(dest.x1, dest.y0)),
        to_screen(Point::new(dest.x1, dest.y1)),
        to_screen(Point::new(dest.x0, dest.y1)),
    ];
    let mesh = clip_mesh_to_quad(&mesh, quad);
    let mesh = crate::camera::feather_cameo_mesh(&mesh, shape, gw, gh, &to_screen_geometry, unit);
    clip_reveal_mesh(mesh, w, h, reveal, &to_screen)
}

/// The size a recorded Cameo's outline is built at and the map back to shape-local space: the
/// effective size on the slide when `placement` is grouped and its group space stretches the shape
/// (the same normalization `Renderer::scaled_geometry` applies to grouped shapes), or the local
/// size and identity for a top-level shape (whose local outline the poster renderer keeps, since
/// `placed::text_space` normalizes only at `depth > 0`). The scale comes from the slide-space
/// placement, not the screen transform, so the view's zoom and a top-level animation scaling never
/// rebuild the outline the poster keeps at its local size.
pub(crate) fn effective_geometry(placement: CameoPlacement) -> (f64, f64, Affine) {
    let (w, h) = (placement.size.0.max(1e-6), placement.size.1.max(1e-6));
    let Some(rel) = placement.slide else { return (w, h, Affine::IDENTITY) };
    let c = rel.as_coeffs();
    let (sx, sy) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
    let ok = |k: f64| k.is_finite() && k > 1e-9;
    let (gw, gh) = (w * sx, h * sy);
    if !ok(sx) || !ok(sy) || !gw.is_finite() || !gh.is_finite() || ((sx - 1.0).abs() < 1e-9 && (sy - 1.0).abs() < 1e-9) {
        return (w, h, Affine::IDENTITY);
    }
    (gw, gh, Affine::scale_non_uniform(1.0 / sx, 1.0 / sy))
}

fn clip_reveal_mesh(mesh: egui::Mesh, w: f64, h: f64, reveal: Option<[f64; 4]>, to_screen: &dyn Fn(Point) -> Pos2) -> egui::Mesh {
    let Some([l, t, r, b]) = reveal else { return mesh };
    if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite() && l < r && t < b) {
        return egui::Mesh::default();
    }
    let quad = [
        to_screen(Point::new(l * w, t * h)),
        to_screen(Point::new(r * w, t * h)),
        to_screen(Point::new(r * w, b * h)),
        to_screen(Point::new(l * w, b * h)),
    ];
    clip_mesh_to_quad(&mesh, quad)
}

#[derive(Clone, Copy)]
struct ClipVertex {
    pos: Pos2,
    uv: Pos2,
    color: Color32,
}

/// Clip every mesh triangle to the convex quad of the padded picture destination, interpolating
/// positions and texture coordinates so negative crop stays padding during recorded playback.
pub(crate) fn clip_mesh_to_quad(mesh: &egui::Mesh, quad: [Pos2; 4]) -> egui::Mesh {
    let area = (0..4)
        .map(|i| {
            let a = quad[i];
            let b = quad[(i + 1) % 4];
            a.x * b.y - b.x * a.y
        })
        .sum::<f32>();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut out = egui::Mesh::with_texture(mesh.texture_id);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let mut poly: Vec<ClipVertex> =
            tri.iter().filter_map(|i| mesh.vertices.get(*i as usize)).map(|v| ClipVertex { pos: v.pos, uv: v.uv, color: v.color }).collect();
        if poly.len() != 3 {
            continue;
        }
        for edge in 0..4 {
            let (a, b) = (quad[edge], quad[(edge + 1) % 4]);
            let side = |p: Pos2| ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) * sign;
            let mut clipped = Vec::with_capacity(poly.len() + 1);
            for i in 0..poly.len() {
                let prev = poly[i];
                let cur = poly[(i + 1) % poly.len()];
                let sp = side(prev.pos);
                let sc = side(cur.pos);
                let inside = |s: f32| s >= -1e-4;
                let lerp = |t: f32| {
                    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8;
                    let color = Color32::from_rgba_premultiplied(
                        mix(prev.color.r(), cur.color.r()),
                        mix(prev.color.g(), cur.color.g()),
                        mix(prev.color.b(), cur.color.b()),
                        mix(prev.color.a(), cur.color.a()),
                    );
                    ClipVertex { pos: prev.pos + (cur.pos - prev.pos) * t, uv: prev.uv + (cur.uv - prev.uv) * t, color }
                };
                let denom = sp - sc;
                let t = if denom.abs() < 1e-12 { 0.0 } else { (sp / denom).clamp(0.0, 1.0) };
                if inside(sc) {
                    if !inside(sp) {
                        clipped.push(lerp(t));
                    }
                    clipped.push(cur);
                } else if inside(sp) {
                    clipped.push(lerp(t));
                }
            }
            poly = clipped;
            if poly.len() < 3 {
                break;
            }
        }
        if poly.len() >= 3 {
            let base = out.vertices.len() as u32;
            for v in &poly {
                out.vertices.push(egui::epaint::Vertex { pos: v.pos, uv: v.uv, color: v.color });
            }
            for i in 1..poly.len() - 1 {
                out.add_triangle(base, base + i as u32, base + i as u32 + 1);
            }
        }
    }
    out
}

/// The screen-space mesh of a recorded Cameo's playing frame, for masking an overlay to the frame
/// it actually painted: its Camera Shape outline under the same composed placement.
pub fn cameo_clip_mask(doc: &Presentation, slide: usize, id: ShapeId, placement: CameoPlacement, crop: [f64; 4]) -> Option<egui::Mesh> {
    cameo_clip_mask_clipped(doc, slide, id, placement, crop, None)
}

/// [`cameo_clip_mask`] with an animation reveal clip applied to the mask.
pub fn cameo_clip_mask_clipped(
    doc: &Presentation,
    slide: usize,
    id: ShapeId,
    placement: CameoPlacement,
    crop: [f64; 4],
    reveal: Option<[f64; 4]>,
) -> Option<egui::Mesh> {
    let shape = doc.slides.get(slide).and_then(|s| s.shape(id)).filter(|sh| cameo_clip(sh).is_some())?;
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    Some(recorded_clip_mesh(shape, placement, egui::TextureId::Managed(0), full, crop, reveal))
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

    #[test]
    fn a_media_request_only_controls_the_voice_from_its_own_slide() {
        let (mut doc, id, _) = deck(4100, wav_level(0.2, 0.5));
        let media = doc.add_media("other.wav", "audio/wav", wav_level(0.2, 0.25)).expect("media");
        let mut second = (*doc.slides[0]).clone();
        second.id = deckcraft_model::SlideId(2);
        second.shapes = vec![Shape {
            id,
            xfrm: Some(Xfrm::new(0.0, 0.0, 120.0, 40.0)),
            kind: ShapeKind::Media(MediaClip { media, volume: 1.0, ..Default::default() }),
            ..Default::default()
        }];
        doc.slides.push(Arc::new(second));
        let mut host = MediaHost::new(None);
        host.request(1, &doc, 0, "play", (id, None), Owner::Show);
        assert!(host.is_playing(id));
        host.request(1, &doc, 1, "pause", (id, None), Owner::Show);
        assert!(host.is_playing(id), "pause from another slide's clip must not touch the voice");
        host.request(1, &doc, 1, "stop", (id, None), Owner::Show);
        assert!(host.is_playing(id), "stop from another slide's clip must not touch the voice");
        host.request(1, &doc, 0, "stop", (id, None), Owner::Show);
        assert!(!host.is_playing(id));
    }

    #[test]
    fn a_recorded_cameos_negative_crop_keeps_padding_like_crop_dest() {
        let mut doc = Presentation::default();
        let media = doc.add_media("cameo.mp4", "video/mp4", vec![0u8; 16]).expect("clip");
        let id = ShapeId(77);
        let shape = Shape {
            id,
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: ShapeKind::Picture { fill: PictureFill::default() },
            geom: deckcraft_model::Geom::preset("rect"),
            cameo: Some(deckcraft_model::Cameo::recorded(media)),
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(shape.clone());
        let placement = CameoPlacement { screen: Xfrm::new(0.0, 0.0, 100.0, 100.0).affine(), size: (100.0, 100.0), slide: None };
        let crop = [-0.2, -0.1, -0.2, -0.1];
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let mesh = recorded_clip_mesh(&shape, placement, egui::TextureId::Managed(0), full, crop, None);
        let dest = deckcraft_render::crop_dest(deckcraft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), crop);
        assert!(!mesh.vertices.is_empty(), "padded playback still paints the inner picture");
        let min_x = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min);
        let max_x = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max);
        let min_y = mesh.vertices.iter().map(|v| v.pos.y).fold(f32::INFINITY, f32::min);
        let max_y = mesh.vertices.iter().map(|v| v.pos.y).fold(f32::NEG_INFINITY, f32::max);
        assert!((min_x - dest.x0 as f32).abs() < 0.5, "left padding {} vs {}", min_x, dest.x0);
        assert!((max_x - dest.x1 as f32).abs() < 0.5, "right padding {} vs {}", max_x, dest.x1);
        assert!((min_y - dest.y0 as f32).abs() < 0.5, "top padding {} vs {}", min_y, dest.y0);
        assert!((max_y - dest.y1 as f32).abs() < 0.5, "bottom padding {} vs {}", max_y, dest.y1);
        assert!(mesh.vertices.iter().all(|v| v.uv.x >= -1e-3 && v.uv.x <= 1.001 && v.uv.y >= -1e-3 && v.uv.y <= 1.001));
        let mask = cameo_clip_mask(&doc, 0, id, placement, crop).expect("a padded Cameo has a mask");
        let mask_min_x = mask.vertices.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min);
        let mask_max_x = mask.vertices.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max);
        assert!((mask_min_x - dest.x0 as f32).abs() < 0.5 && (mask_max_x - dest.x1 as f32).abs() < 0.5, "mask uses padded coverage");
    }

    /// A recorded Cameo's overlay mask follows its Camera Shape instead of its rectangular box.
    #[test]
    fn a_recorded_cameos_overlay_mask_follows_its_cameo_outline() {
        let mut doc = Presentation::default();
        let media = doc.add_media("cameo.mp4", "video/mp4", vec![0u8; 16]).expect("clip");
        let id = ShapeId(42);
        let shape = Shape {
            id,
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: ShapeKind::Picture { fill: PictureFill::default() },
            geom: deckcraft_model::Geom::preset("ellipse"),
            cameo: Some(deckcraft_model::Cameo::recorded(media)),
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(shape);
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 100.0));
        let placement = CameoPlacement {
            screen: deckcraft_geom::Affine::translate(deckcraft_geom::Vec2::new(10.0, 20.0)) * Xfrm::new(0.0, 0.0, 100.0, 100.0).affine(),
            size: (100.0, 100.0),
            slide: None,
        };
        let mask = cameo_clip_mask(&doc, 0, id, placement, [0.0; 4]).expect("a recorded Cameo has a mask");
        let centre = rect.center();
        assert!(mask.vertices.iter().all(|v| v.pos.distance(centre) <= 50.5), "the mask stays inside the round Camera Shape, not its box corners");
    }

    /// First mixed sample of shape `id`, after its audio has decoded.
    fn level(host: &MediaHost, doc_uid: u64, id: ShapeId) -> f32 {
        assert!(host.player.wait_loaded(key(doc_uid, id), std::time::Duration::from_secs(5)), "decode");
        let mut buf = vec![0.0f32; 4];
        host.player.render(&mut buf, 1, 8_000);
        buf[0]
    }

    #[test]
    fn another_documents_voice_does_not_replace_the_active_documents_voice() {
        let (origin, id, _) = deck(4000, wav_level(0.05, 0.5));
        let (active, _, active_clip) = deck(4000, wav_level(0.10, 0.25));
        let mut host = MediaHost::new(None);
        host.play(2, &active, id, &active_clip, None, Owner::Editor);
        assert!(host.is_playing_in(2, id), "the active document has its own editor voice");
        assert!(host.request(1, &origin, 0, "play", (id, None), Owner::Editor), "the other document's clip gets its own voice");
        assert!(host.is_playing_in(2, id), "the active document's voice keeps playing");
        assert_eq!(host.owner_in(2, id), Some(Owner::Editor));
        assert_eq!(host.clip_in(2, id).map(|clip| clip.media), Some(active_clip.media), "the active document's voice keeps its clip");
        assert!(host.is_playing_in(1, id), "the origin document's voice runs independently");
    }

    #[test]
    fn playback_follows_the_document_and_the_clip() {
        let (loud_doc, id, loud) = deck(4000, wav_level(0.05, 0.5));
        let (quiet_doc, _, quiet) = deck(4000, wav_level(0.10, 0.25));
        let mut host = MediaHost::new(None);

        host.play(1, &loud_doc, id, &loud, None, Owner::Editor);
        let sample = level(&host, 1, id);
        assert!((sample - 0.5).abs() < 0.02, "loud sample {sample}");
        let dur = host.status(id).map(|s| s.duration).unwrap_or(-1.0);
        assert!((dur - 0.05).abs() < 0.01, "loud duration {dur}");
        let loud_bytes = &loud_doc.media(loud.media).expect("media").data;
        let ptr = Arc::as_ptr(loud_bytes) as usize;
        assert!(host.durations.get(&ptr).is_some_and(|p| Arc::ptr_eq(&p.source, loud_bytes)));

        // Replacing the clip on the same shape plays the new bytes, not the voice already running.
        host.play(1, &quiet_doc, id, &quiet, None, Owner::Editor);
        let sample = level(&host, 1, id);
        assert!((sample - 0.25).abs() < 0.02, "replaced sample {sample}");
        let dur = host.status(id).map(|s| s.duration).unwrap_or(-1.0);
        assert!((dur - 0.10).abs() < 0.01, "replaced duration {dur}");
        assert_eq!(host.player.keys(), vec![key(1, id)]);

        // A second deck reuses the shape id. Leaving the first deck stops its voice.
        host.set_document(Some(2));
        assert!(host.status(id).is_none(), "the previous document's voice is gone");
        host.play(2, &loud_doc, id, &loud, None, Owner::Editor);
        let sample = level(&host, 2, id);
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
        assert_eq!(host.gifs.get(&(1, id)).map(|c| c.0), Some(10.0));
        host.gifs(1, &a, 0, 12.0, &none);
        assert_eq!(host.gifs.get(&(1, id)).map(|c| c.0), Some(10.0), "the same document keeps its clock");
        host.gifs(2, &b, 0, 50.0, &none);
        assert_eq!(host.gifs.get(&(2, id)).map(|c| c.0), Some(50.0), "a new document starts its own clock");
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
        assert!(host.player.wait_loaded(key(uid, id), std::time::Duration::from_secs(5)), "decode");
        assert!(host.status(id).is_some_and(|s| s.error.is_none()), "Vorbis decodes");
        let mut buf = vec![0.0f32; 22_050];
        host.player.render(&mut buf, 1, 44_100);
        // The fixture's sine is −21 dB, so a peak near 0.09 means it is sounding.
        let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.04, "the audio track sounds: peak {peak}");
        assert!(host.videos.get(&(uid, id)).is_some_and(|v| v.feed.is_none()), "VP8 opens no video feed");
        host.tick_clock(0.1, &mut s);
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

    /// A slide with a Cameo picture whose marker names `cameo` (`recorded`) or nothing (`live`),
    /// in the shape of its Camera Shape (`round`), as `show.cameo` commits one.
    fn cameo_deck(round: bool, recorded: bool) -> (Presentation, ShapeId, deckcraft_model::MediaId) {
        let mut doc = Presentation::default();
        let poster = doc.add_media("cameo1.png", "image/png", vec![0u8; 8]).expect("poster");
        let media = doc.add_media("cameo1.mp4", "video/mp4", vec![0u8; 16]).expect("media");
        let id = ShapeId(9021);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.push(Shape {
            id,
            xfrm: Some(Xfrm::new(10.0, 20.0, 120.0, 100.0)),
            kind: ShapeKind::Picture { fill: PictureFill { media: poster, crop: [0.1, 0.0, 0.1, 0.0], ..Default::default() } },
            geom: deckcraft_model::Geom::Preset { name: if round { "ellipse" } else { "rect" }.into(), adj: vec![] },
            cameo: Some(if recorded { deckcraft_model::Cameo::recorded(media) } else { deckcraft_model::Cameo::live() }),
            ..Default::default()
        });
        (doc, id, media)
    }

    /// A recorded Cameo inside a group (translated at first, then the group scaled 2x): the
    /// playback list carries it with the box the group actually draws it in, so the show starts
    /// it on slide entry and frames it there instead of leaving the poster on screen.
    #[test]
    fn a_recorded_cameo_inside_a_group_plays_in_the_groups_box() {
        let (doc, id, _) = cameo_deck(false, true);
        let inner = doc.slides[0].shape(id).expect("cameo").clone();
        let build = |gx: Xfrm, ch: Xfrm| {
            let mut doc = Presentation::default();
            std::sync::Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: ShapeId(77),
                xfrm: Some(gx),
                kind: ShapeKind::Group { children: vec![inner.clone()], child: ch },
                ..Default::default()
            }];
            doc
        };
        // Child space equals the placed box: pure translation by the group's position.
        let moved = build(Xfrm::new(100.0, 100.0, 240.0, 200.0), Xfrm::new(0.0, 0.0, 240.0, 200.0));
        let m = slide_media(&moved, 0).into_iter().find(|m| m.id == id).expect("the nested Cameo is listed");
        assert!(m.clip.video && m.clip.autoplay, "the recorded take enters with its slide");
        assert_eq!((m.xfrm.x, m.xfrm.y, m.xfrm.w, m.xfrm.h), (110.0, 120.0, 120.0, 100.0), "translated by the group");
        // The same group placed twice as wide: the clip's box scales with it.
        let scaled = build(Xfrm::new(100.0, 100.0, 480.0, 400.0), Xfrm::new(0.0, 0.0, 240.0, 200.0));
        let m = slide_media(&scaled, 0).into_iter().find(|m| m.id == id).expect("the scaled Cameo is listed");
        assert_eq!((m.xfrm.x, m.xfrm.y, m.xfrm.w, m.xfrm.h), (120.0, 140.0, 240.0, 200.0), "scaled 2x with the group");
    }

    #[test]
    fn a_recorded_cameo_plays_its_clip_inside_its_picture_frame() {
        let (mut doc, id, media) = cameo_deck(true, true);
        {
            let cameo = std::sync::Arc::make_mut(&mut doc.slides[0]).shape_mut(id).expect("shape").cameo.as_mut().expect("cameo");
            cameo.volume = Some(0.4);
            cameo.duration_ms = Some(2_500);
            cameo.playback = Some(MediaClip { trim_start_ms: 100, trim_end_ms: 200, fade_in_ms: 50, fade_out_ms: 75, ..Default::default() });
        }
        let listed = slide_media(&doc, 0);
        let m = listed.iter().find(|m| m.id == id).expect("a recorded Cameo is a playing clip");
        let clip = &m.clip;
        assert_eq!((m.xfrm.x, m.xfrm.y, m.xfrm.w, m.xfrm.h), (10.0, 20.0, 120.0, 100.0), "the picture's frame");
        assert_eq!(clip.media, media);
        assert!(clip.video, "the recording is painted as frames");
        assert!(clip.autoplay, "a recorded Cameo starts with its slide");
        assert_eq!(clip.crop, [0.1, 0.0, 0.1, 0.0], "the picture's crop still applies");
        assert_eq!(clip.volume, 0.4, "an imported level is kept, so the clip's sound plays");
        assert_eq!(clip.duration_ms, 2_500, "the accepted length limits playback");
        assert_eq!(
            (clip.trim_start_ms, clip.trim_end_ms, clip.fade_in_ms, clip.fade_out_ms),
            (100, 200, 50, 75),
            "imported clip playback metadata is kept"
        );
        assert_eq!(find_clip(&doc, id, None).map(|c| c.media), Some(media), "a media cue finds it too");
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let rect = placement.screen_rect();
        let mask = cameo_clip_mask(&doc, 0, id, placement, [0.0; 4]).expect("a round Camera Shape clips its playing frame");
        assert!(
            mask.vertices.iter().all(|v| {
                let d = v.pos - rect.center();
                (d.x / 60.0).powi(2) + (d.y / 50.0).powi(2) <= 1.02
            }),
            "the mask follows the 120x100 ellipse"
        );
    }

    /// A recorded Cameo that waits for a click is clicked to play; one that autoplays keeps the
    /// picture's click, so the show still advances over it.
    #[test]
    fn a_recorded_cameo_waiting_for_a_click_plays_on_one() {
        let media = MediaClip { media: deckcraft_model::MediaId(7), ..Default::default() };
        assert!(click_plays(false, &media), "a media shape is always clicked");
        let playing = MediaClip { video: true, autoplay: true, ..media.clone() };
        assert!(!click_plays(true, &playing), "an autoplaying Cameo keeps the picture's click");
        let waiting = MediaClip { autoplay: false, ..playing.clone() };
        assert!(click_plays(true, &waiting), "a Cameo waiting for a click starts on one");
        // The clip `slide_media` builds for a Cameo with `autoplay` off is the waiting one.
        let (mut doc, id, _) = cameo_deck(true, true);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shape_mut(id).expect("shape");
        shape.cameo.as_mut().expect("cameo").autoplay = false;
        let listed = slide_media(&doc, 0);
        let clip = &listed.iter().find(|m| m.id == id).expect("the Cameo's clip").clip;
        assert!(click_plays(is_recorded_cameo(&doc, 0, id), clip), "the picker's Cameo starts on a click");
    }

    #[test]
    fn a_live_cameo_is_not_a_playing_clip() {
        let (doc, id, _) = cameo_deck(true, false);
        assert!(slide_media(&doc, 0).iter().all(|m| m.id != id), "nothing is recorded to play");
        assert!(find_clip(&doc, id, Some(0)).is_none());
    }

    /// The video plays in the picture's own orientation: the turn rotates the outline in the box's
    /// pixels (so a non-square box is not sheared) and the flips mirror it, while the texture's UVs
    /// stay put.
    #[test]
    fn a_turned_cameo_paints_its_video_in_the_pictures_orientation() {
        let round = |p: (f64, f64), rot: f64, flip_h: bool, flip_v: bool| {
            let x = Xfrm { rot, flip_h, flip_v, ..Xfrm::new(0.0, 0.0, 200.0, 100.0) };
            let q = x.affine() * Point::new(p.0 * 200.0, p.1 * 100.0);
            ((q.x / 200.0 * 1000.0).round() / 1000.0, (q.y / 100.0 * 1000.0).round() / 1000.0)
        };
        let corner = (0.0, 0.0); // the box's top-left
        assert_eq!(round(corner, 0.0, false, false), (0.0, 0.0), "no turn: the corner stays");
        // 90°: (-100, -50) px -> (50, -100) px -> 0.75, -0.5 of a 200x100 box.
        assert_eq!(round(corner, 90.0, false, false), (0.75, -0.5), "a quarter turn in pixels");
        assert_eq!(round(corner, 0.0, true, false), (1.0, 0.0), "a horizontal flip mirrors it");
        assert_eq!(round(corner, 0.0, false, true), (0.0, 1.0), "a vertical flip mirrors it down");
        // 45°: the diamond's extremes stay on the box's centre lines, not on an ellipse.
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let turned: Vec<_> = corners.iter().map(|p| round(*p, 45.0, false, false)).collect();
        assert!(turned.iter().all(|(_, y)| (y - 0.5).abs() > 0.2), "a 45° turn lifts the corners off the middle row: {turned:?}");
        assert!(turned.iter().any(|(x, _)| *x < 0.0 || *x > 1.0), "and pushes them out sideways: {turned:?}");
    }

    #[test]
    fn a_round_camera_shape_clips_the_playing_frame_and_a_rectangle_does_not() {
        let (round, id, _) = cameo_deck(true, true);
        let m = slide_media(&round, 0).into_iter().find(|m| m.id == id).expect("the Cameo is listed");
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let rect = placement.screen_rect();
        let ellipse = cameo_clip_mask(&round, 0, id, placement, [0.0; 4]).expect("a round Cameo has a mask");
        assert!(ellipse.vertices.len() > 4, "the curve is flattened, not four corners");
        assert!(
            ellipse.vertices.iter().all(|v| {
                let d = v.pos - rect.center();
                (d.x / 60.0).powi(2) + (d.y / 50.0).powi(2) <= 1.02
            }),
            "the mask stays inside the 120x100 ellipse"
        );

        let (square, id, _) = cameo_deck(false, true);
        let m = slide_media(&square, 0).into_iter().find(|m| m.id == id).expect("the Cameo is listed");
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let rect = placement.screen_rect();
        let box_mask = cameo_clip_mask(&square, 0, id, placement, [0.0; 4]).expect("a rectangle has a mask");
        assert!(box_mask.vertices.iter().any(|v| v.pos.distance(rect.center()) > 60.0), "the rectangular mask reaches the box corners");
    }

    #[test]
    fn a_media_shape_in_a_hidden_group_is_not_collected() {
        let mut doc = Presentation::default();
        let media = MediaClip { media: deckcraft_model::MediaId(1), video: true, ..Default::default() };
        let inner = Shape { id: ShapeId(82), xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)), kind: ShapeKind::Media(media), ..Default::default() };
        let group = Shape {
            id: ShapeId(83),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: ShapeKind::Group { children: vec![inner], child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            hidden: true,
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(group);
        assert!(slide_media(&doc, 0).iter().all(|m| m.id != ShapeId(82)), "a media shape in a hidden group is not collected");
    }

    #[test]
    fn hidden_recorded_cameos_are_not_playback_layers() {
        let (mut hidden, id, _) = cameo_deck(true, true);
        Arc::make_mut(&mut hidden.slides[0]).shape_mut(id).expect("shape").hidden = true;
        assert!(slide_media(&hidden, 0).iter().all(|m| m.id != id), "a directly hidden Cameo does not paint");

        let (doc, id, _) = cameo_deck(true, true);
        let inner = doc.slides[0].shape(id).expect("cameo").clone();
        let mut grouped = Presentation::default();
        std::sync::Arc::make_mut(&mut grouped.slides[0]).shapes = vec![Shape {
            id: ShapeId(78),
            xfrm: Some(Xfrm::new(0.0, 0.0, 200.0, 200.0)),
            kind: ShapeKind::Group { children: vec![inner], child: Xfrm::new(0.0, 0.0, 200.0, 200.0) },
            hidden: true,
            ..Default::default()
        }];
        assert!(slide_media(&grouped, 0).iter().all(|m| m.id != id), "a Cameo in a hidden group does not paint");
    }

    #[test]
    fn a_grouped_videos_box_follows_the_groups_rotation() {
        let mut doc = Presentation::default();
        let media = MediaClip { media: deckcraft_model::MediaId(1), video: true, ..Default::default() };
        let inner = Shape { id: ShapeId(80), xfrm: Some(Xfrm::new(0.0, 0.0, 200.0, 100.0)), kind: ShapeKind::Media(media), ..Default::default() };
        let group = Shape {
            id: ShapeId(81),
            xfrm: Some(Xfrm { rot: 90.0, ..Xfrm::new(100.0, 100.0, 200.0, 100.0) }),
            kind: ShapeKind::Group { children: vec![inner], child: Xfrm::new(0.0, 0.0, 200.0, 100.0) },
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(group);
        let m = slide_media(&doc, 0).into_iter().find(|m| m.id == ShapeId(80)).expect("the grouped video is listed");
        assert!((m.xfrm.w - 100.0).abs() < 0.5 && (m.xfrm.h - 200.0).abs() < 0.5, "the rotated group gives a 100x200 box: {:?}", m.xfrm);
    }

    #[test]
    fn a_grouped_recordings_placement_carries_the_groups_flip() {
        let (doc, id, _) = cameo_deck(false, true);
        let inner = doc.slides[0].shape(id).expect("cameo").clone();
        let mut grouped = Presentation::default();
        let gx = Xfrm { flip_h: true, ..Xfrm::new(100.0, 100.0, 240.0, 200.0) };
        let ch = Xfrm::new(0.0, 0.0, 240.0, 200.0);
        std::sync::Arc::make_mut(&mut grouped.slides[0]).shapes =
            vec![Shape { id: ShapeId(79), xfrm: Some(gx), kind: ShapeKind::Group { children: vec![inner], child: ch }, ..Default::default() }];
        let m = slide_media(&grouped, 0).into_iter().find(|m| m.id == id).expect("the nested Cameo is listed");
        assert!(m.xfrm.flip_h, "the group flip reaches the recorded clip box");
        assert!(m.affine.determinant() < 0.0, "and the composed affine used for playback and its overlay mask");
    }

    /// A rotated Cameo inside a nonuniformly scaled group keeps the renderer's group-scale-after-
    /// child-rotation affine, in both playback geometry and its overlay mask.
    #[test]
    fn a_rotated_cameo_in_a_nonuniform_group_keeps_the_renderer_affine() {
        let (doc, id, _) = cameo_deck(false, true);
        let mut inner = doc.slides[0].shape(id).expect("cameo").clone();
        let group_xfrm = Xfrm::new(100.0, 50.0, 200.0, 100.0);
        let child_xfrm = Xfrm::new(0.0, 0.0, 100.0, 100.0);
        let cameo_xfrm = Xfrm { rot: 45.0, ..inner.xfrm.expect("cameo box") };
        inner.xfrm = Some(cameo_xfrm);
        let mut grouped = Presentation::default();
        std::sync::Arc::make_mut(&mut grouped.slides[0]).shapes = vec![Shape {
            id: ShapeId(90),
            xfrm: Some(group_xfrm),
            kind: ShapeKind::Group { children: vec![inner], child: child_xfrm },
            ..Default::default()
        }];
        let m = slide_media(&grouped, 0).into_iter().find(|m| m.id == id).expect("the nested Cameo is listed");
        let expected = deckcraft_geom::group_child_affine(&group_xfrm, deckcraft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) * cameo_xfrm.affine();
        for p in [Point::new(0.0, 0.0), Point::new(120.0, 100.0), Point::new(10.0, 20.0)] {
            let got = m.affine * p;
            let want = expected * p;
            assert!(
                (got.x - want.x).abs() < 1e-9 && (got.y - want.y).abs() < 1e-9,
                "local {p:?} maps to {got:?}, expected {want:?} (the group scale applies after the child turn)"
            );
        }
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let mask = cameo_clip_mask(&grouped, 0, id, placement, [0.0; 4]).expect("a recorded Cameo has a mask");
        let corner = m.affine * Point::new(0.0, 0.0);
        let corner = pos2(corner.x as f32, corner.y as f32);
        assert!(
            mask.vertices.iter().any(|v| v.pos.distance(corner) < 0.05),
            "the mask follows the composed group affine, not the collapsed child_to_parent box: expected a vertex at {corner:?}"
        );
    }

    /// A recorded Cameo inside a group stretched 4x across keeps its rounded corners circular,
    /// matching the poster renderer's scaled geometry (#1083), instead of stretching them into
    /// ellipses with the local-size outline.
    #[test]
    fn a_recorded_cameo_in_a_stretched_group_keeps_round_corners() {
        let (doc, id, _) = cameo_deck(false, true);
        let mut inner = doc.slides[0].shape(id).expect("cameo").clone();
        inner.xfrm = Some(Xfrm::new(0.0, 0.0, 100.0, 100.0));
        inner.geom = deckcraft_model::Geom::Preset { name: "roundRect".into(), adj: vec![16667.0] };
        let mut grouped = Presentation::default();
        std::sync::Arc::make_mut(&mut grouped.slides[0]).shapes = vec![Shape {
            id: ShapeId(91),
            xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 100.0)),
            kind: ShapeKind::Group { children: vec![inner.clone()], child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            ..Default::default()
        }];
        let m = slide_media(&grouped, 0).into_iter().find(|m| m.id == id).expect("the nested Cameo is listed");
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let mask = cameo_clip_mask(&grouped, 0, id, placement, [0.0; 4]).expect("a round Camera Shape clips its playing frame");
        let geo = deckcraft_render::shape_geometry(&inner, 400.0, 100.0);
        let mut outline = Vec::new();
        for path in geo.paths.iter().filter(|p| p.fill != deckcraft_geom::preset::FillMode::None) {
            deckcraft_geom::preset_flatten(&path.path, &mut |el| match el {
                deckcraft_geom::PathEl::MoveTo(p) | deckcraft_geom::PathEl::LineTo(p) => outline.push(p),
                _ => {}
            });
        }
        // The slide mapping of this group is the identity on the effective 400x100 outline, so a
        // point on the top-right round corner must appear as a mask vertex there. The local-size
        // outline would sit 4x farther from the right edge at that height.
        let corner = outline.iter().copied().filter(|p| p.x > 390.0 && p.y > 1.0 && p.y < 8.0).max_by(|a, b| a.x.total_cmp(&b.x));
        let corner = corner.expect("the roundRect outline has a point on its top-right corner arc");
        assert!(
            mask.vertices.iter().any(|v| (v.pos.x as f64 - corner.x).abs() < 1e-3 && (v.pos.y as f64 - corner.y).abs() < 1e-3),
            "the mask is missing the effective-size corner vertex {corner:?}"
        );
    }

    /// A top-level recorded Cameo under a horizontal grow/shrink animation keeps the poster
    /// renderer's local-size outline: `placed::text_space` rebuilds geometry only inside a group,
    /// so the local roundRect's corner arc stretches with the shape instead of being rebuilt at
    /// the animated size (which would keep the corners round).
    #[test]
    fn a_top_level_animated_recorded_cameo_keeps_its_local_outline() {
        let (mut doc, id, _) = cameo_deck(false, true);
        {
            let shape = std::sync::Arc::make_mut(&mut doc.slides[0]).shape_mut(id).expect("cameo");
            shape.xfrm = Some(Xfrm::new(0.0, 0.0, 100.0, 100.0));
            shape.geom = deckcraft_model::Geom::Preset { name: "roundRect".into(), adj: vec![16667.0] };
        }
        let inner = doc.slides[0].shape(id).expect("cameo").clone();
        let m = slide_media(&doc, 0).into_iter().find(|m| m.id == id).expect("the Cameo is listed");
        assert!(!m.grouped, "a top-level Cameo is not grouped");
        let state = deckcraft_render::ShapeState { scale: (2.0, 1.0), ..Default::default() };
        let animated = animated_affine(m.affine, m.local, &state);
        let placement = CameoPlacement { screen: animated, size: m.local, slide: m.grouped.then_some(animated) };
        let mask = cameo_clip_mask(&doc, 0, id, placement, [0.0; 4]).expect("a round Camera Shape clips its playing frame");
        let mut outline = Vec::new();
        let geo = deckcraft_render::shape_geometry(&inner, 100.0, 100.0);
        for path in geo.paths.iter().filter(|p| p.fill != deckcraft_geom::preset::FillMode::None) {
            deckcraft_geom::preset_flatten(&path.path, &mut |el| match el {
                deckcraft_geom::PathEl::MoveTo(p) | deckcraft_geom::PathEl::LineTo(p) => outline.push(p),
                _ => {}
            });
        }
        let corner = outline
            .iter()
            .copied()
            .filter(|p| p.x > 80.0 && p.y > 1.0 && p.y < 8.0)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("the local roundRect has a point on its top-right corner arc");
        let want = animated * corner;
        assert!(
            mask.vertices.iter().any(|v| (v.pos.x as f64 - want.x).abs() < 1e-2 && (v.pos.y as f64 - want.y).abs() < 1e-2),
            "the mask keeps the stretched local corner {want:?}, not a rebuilt animated-size outline"
        );
    }

    /// A recorded Cameo's soft edge is measured in the shape's own points: at 2x zoom a 30-point
    /// soft edge feathers 60 screen pixels, not the 30 a rebuilt geometry's normalized mapping
    /// would give.
    #[test]
    fn a_zoomed_recorded_cameos_soft_edge_keeps_its_screen_scale() {
        let mut doc = Presentation::default();
        let media = doc.add_media("cameo.mp4", "video/mp4", vec![0u8; 16]).expect("clip");
        let id = ShapeId(78);
        let shape = Shape {
            id,
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: ShapeKind::Picture { fill: PictureFill::default() },
            geom: deckcraft_model::Geom::preset("rect"),
            cameo: Some(deckcraft_model::Cameo::recorded(media)),
            effects: Some(deckcraft_model::Effects { soft_edge: Some(30.0), ..Default::default() }),
            ..Default::default()
        };
        Arc::make_mut(&mut doc.slides[0]).shapes.push(shape.clone());
        let placement = CameoPlacement { screen: deckcraft_geom::Affine::scale(2.0), size: (100.0, 100.0), slide: None };
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let mesh = recorded_clip_mesh(&shape, placement, egui::TextureId::Managed(0), full, [0.0; 4], None);
        let inside = mesh
            .vertices
            .iter()
            .find(|v| (v.pos.x - 50.0).abs() < 1e-3 && (v.pos.y - 50.0).abs() < 1e-3)
            .expect("the feathered square has a vertex 50 px from both edges");
        assert!(inside.color.a() > 150 && inside.color.a() < 240, "a 30-point soft edge at 2x fades 60 px: {inside:?}");
    }

    #[test]
    fn a_concave_recorded_cameo_keeps_its_camera_shape() {
        let (mut doc, id, _) = cameo_deck(false, true);
        let shape = Arc::make_mut(&mut doc.slides[0]).shape_mut(id).expect("shape");
        shape.geom = deckcraft_model::Geom::preset("star5");
        let m = slide_media(&doc, 0).into_iter().find(|m| m.id == id).expect("the Cameo is listed");
        let placement = CameoPlacement { screen: m.affine, size: m.local, slide: m.grouped.then_some(m.affine) };
        let mask = cameo_clip_mask(&doc, 0, id, placement, [0.0; 4]).expect("a concave Cameo has a mask");
        assert!(mask.indices.len() > 6, "a star is tessellated beyond a rectangle's two triangles: {} indices", mask.indices.len());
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
        assert!(host.videos.get(&(1, extra)).is_some_and(|v| v.feed.is_none()), "the shape past the cap has no picture");
        host.stop(ShapeId(5000));
        host.play(1, &doc, extra, &clip, None, Owner::Editor);
        assert!(host.videos.get(&(1, extra)).is_some_and(|v| v.feed.is_some()), "a freed decoder is taken on the next play");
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
        assert!(host.videos.get(&(1, extra)).is_some_and(|v| v.feed.is_none()));
        // Still at the cap: a seek does not exceed it.
        host.seek(1, &doc, extra, &clip, 0.0, Owner::Editor);
        assert!(host.videos.get(&(1, extra)).is_some_and(|v| v.feed.is_none()));
        host.stop(ShapeId(7000));
        host.seek(1, &doc, extra, &clip, 0.0, Owner::Editor);
        assert!(host.videos.get(&(1, extra)).is_some_and(|v| v.feed.is_some()), "the seek got a decoder");
        assert_eq!(host.videos.values().filter(|v| v.feed.is_some()).count(), MAX_VIDEO_FEEDS);
    }

    /// A positive crop window narrower than one percent keeps its own width instead of being
    /// expanded by the recorded-playback mapping.
    #[test]
    fn a_narrow_positive_crop_keeps_its_source_window() {
        let crop = crop_uv([0.5, 0.0, 0.495, 0.0]);
        assert!((crop.min.x - 0.5).abs() < 1e-6, "left starts at 0.5: {:?}", crop);
        assert!((crop.max.x - 0.505).abs() < 1e-6, "right ends at 1 - 0.495: {:?}", crop);
    }

    /// A recorded Cameo's picture `fill_rect` insets its frame exactly where the poster draws it.
    #[test]
    fn a_recorded_cameos_fill_rect_matches_the_posters_inset() {
        let shape = Shape {
            id: ShapeId(81),
            xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            kind: ShapeKind::Picture { fill: PictureFill { mode: PictureMode::Stretch { fill_rect: [0.1, 0.0, 0.2, 0.0] }, ..Default::default() } },
            geom: deckcraft_model::Geom::preset("rect"),
            ..Default::default()
        };
        let placement = CameoPlacement { screen: Xfrm::new(0.0, 0.0, 100.0, 100.0).affine(), size: (100.0, 100.0), slide: None };
        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let mesh = recorded_clip_mesh(&shape, placement, egui::TextureId::Managed(0), full, [0.0; 4], None);
        let min_x = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min);
        let max_x = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max);
        assert!((min_x - 10.0).abs() < 0.5, "the frame starts at the inset left edge: {min_x}");
        assert!((max_x - 80.0).abs() < 0.5, "the frame ends at the inset right edge: {max_x}");
    }
}
