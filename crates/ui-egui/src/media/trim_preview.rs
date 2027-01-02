use std::sync::Arc;
use std::time::Duration;

use deckcraft_media::{ClipParams, Frame, PlayState, VideoFeed, VoiceSpec};
use deckcraft_model::{MediaClip, Presentation, ShapeId};
use egui::load::SizedTexture;

use super::{MAX_VIDEO_FEEDS, MediaHost};
use crate::FilePlace;
use crate::i18n::fmt;

// Ordinary voices use keys derived from u32 shape IDs.
const PREVIEW_KEY: u64 = u64::MAX;

#[cfg(test)]
impl MediaHost {
    pub(crate) fn has_trim_preview_voice(&self) -> bool {
        self.player.status(PREVIEW_KEY).is_some()
    }
}

#[derive(Clone)]
pub(crate) struct TrimTarget {
    pub document: u64,
    pub place: FilePlace,
    pub shape: ShapeId,
    pub(crate) clip: MediaClip,
    pub(crate) source: Option<Arc<Vec<u8>>>,
}

impl PartialEq for TrimTarget {
    fn eq(&self, other: &Self) -> bool {
        self.matches_clip(other.document, other.place, other.shape, &other.clip, other.source.as_ref())
    }
}

impl TrimTarget {
    pub(crate) fn capture(document: u64, place: FilePlace, shape: ShapeId, clip: &MediaClip, doc: &Presentation) -> Self {
        Self { document, place, shape, clip: clip.clone(), source: doc.media(clip.media).map(|item| item.data.clone()) }
    }

    pub(crate) fn matches(&self, document: u64, place: FilePlace, shape: ShapeId, clip: &MediaClip, doc: &Presentation) -> bool {
        self.matches_clip(document, place, shape, clip, doc.media(clip.media).map(|item| &item.data))
    }

    fn matches_clip(&self, document: u64, place: FilePlace, shape: ShapeId, clip: &MediaClip, source: Option<&Arc<Vec<u8>>>) -> bool {
        self.document == document
            && self.place == place
            && self.shape == shape
            && &self.clip == clip
            && match (&self.source, source) {
                (Some(expected), Some(current)) => Arc::ptr_eq(expected, current),
                (None, None) => true,
                _ => false,
            }
    }
}

pub(super) struct TrimPreview {
    target: TrimTarget,
    video: Option<PreviewVideo>,
    audio_output: Option<u64>,
    warning: Option<PreviewMessage>,
}

/// Feedback can outlive the completed voice and decoder until Trim Media draws again.
pub(super) struct FinishedPreviewFailure {
    target: TrimTarget,
    error: PreviewMessage,
}

/// Keep deferred feedback in source form until the dialog reads it in the current language.
struct PreviewMessage {
    key: &'static str,
    detail: Option<String>,
}

impl PreviewMessage {
    fn with_detail(key: &'static str, detail: String) -> Self {
        Self { key, detail: Some(detail) }
    }

    fn localized(&self) -> String {
        let text = tl!(self.key);
        match &self.detail {
            Some(error) => fmt(text, &[("error", error)]),
            None => text.to_owned(),
        }
    }
}

impl From<&'static str> for PreviewMessage {
    fn from(key: &'static str) -> Self {
        Self { key, detail: None }
    }
}

enum PreviewFailure {
    OutputInterrupted,
    AudioDecode(String),
}

impl PreviewFailure {
    fn message(self, video_continues: bool) -> PreviewMessage {
        match self {
            Self::OutputInterrupted if video_continues => "Audio output stopped during the preview. Video can continue.".into(),
            Self::OutputInterrupted => "Audio output stopped during the preview.".into(),
            Self::AudioDecode(error) if video_continues => {
                PreviewMessage::with_detail("Video preview continues without audio because the track failed: {error}", error)
            }
            Self::AudioDecode(error) => PreviewMessage::with_detail("Audio preview failed: {error}", error),
        }
    }
}

impl TrimPreview {
    fn take_failure(&mut self, output_failure_count: u64, track_error: Option<String>) -> Option<PreviewFailure> {
        if self.audio_output.take_if(|previous| *previous != output_failure_count).is_some() {
            Some(PreviewFailure::OutputInterrupted)
        } else {
            track_error.map(PreviewFailure::AudioDecode)
        }
    }
}

struct PreviewVideo {
    feed: VideoFeed,
    frame: Option<Arc<Frame>>,
    texture: Option<egui::TextureHandle>,
}

pub(crate) enum TrimPreviewFrame {
    Inactive,
    Playing,
    Video(Option<SizedTexture>),
}

impl MediaHost {
    pub(crate) fn start_trim_preview(
        &mut self,
        target: TrimTarget,
        doc: &Presentation,
        clip: &MediaClip,
        trim: ClipParams,
        now: f64,
    ) -> Result<(), String> {
        self.stop_trim_preview();
        let item = doc.media(clip.media).filter(|item| !item.data.is_empty()).ok_or_else(|| tl!("The clip has no media available to preview."))?;
        let bytes = &item.data;
        let duration = if clip.duration_ms > 0 { f64::from(clip.duration_ms) / 1000.0 } else { self.duration_of(bytes) };
        if !duration.is_finite() || duration <= 0.0 {
            return Err(tl!("DeckCraft couldn't determine the clip's duration.").into());
        }
        let (played_start, played_end) = trim.range(duration);
        if (trim.trim_start > 0.0 || trim.trim_end > 0.0) && played_start == 0.0 && played_end == duration {
            return Err(tl!("The trim must leave at least 0.01 seconds to play.").into());
        }
        let info = deckcraft_media::probe(bytes).ok();
        let audio_decodable = info.as_ref().and_then(|info| info.audio.as_ref()).is_some_and(|audio| audio.decodable);
        let mut warning = None;
        let video = if clip.video {
            let feed = (self.live_video_feeds(None) < MAX_VIDEO_FEEDS).then(|| VideoFeed::new(Arc::clone(bytes))).transpose();
            match feed {
                Ok(Some(mut feed)) => {
                    feed.seek(played_start);
                    if trim.volume > 0.0 {
                        if !audio_decodable {
                            warning = Some("Video preview is available, but this clip has no decodable audio track.".into());
                        } else if !self.player.has_output() {
                            warning = Some("Video preview is silent because audio output is unavailable.".into());
                        }
                    }
                    Some(PreviewVideo { feed, frame: None, texture: None })
                }
                Ok(None) => {
                    if trim.volume > 0.0 && audio_decodable && self.player.has_output() {
                        warning = Some("Video preview is unavailable at the decoder limit. Playing audio only.".into());
                        None
                    } else {
                        return Err(tl!("Stop another video before previewing this one.").into());
                    }
                }
                Err(error) => {
                    if trim.volume > 0.0 && audio_decodable && self.player.has_output() {
                        warning = Some(PreviewMessage::with_detail("Video preview is unavailable ({error}). Playing audio only.", error.to_string()));
                        None
                    } else if trim.volume > 0.0 && audio_decodable {
                        return Err(fmt(
                            tl!("Video preview is unavailable ({error}), and audio output is unavailable."),
                            &[("error", &error.to_string())],
                        ));
                    } else {
                        return Err(fmt(tl!("Video preview is unavailable ({error})."), &[("error", &error.to_string())]));
                    }
                }
            }
        } else {
            if trim.volume > 0.0 {
                if !audio_decodable {
                    return Err(tl!("DeckCraft couldn't decode audio for preview.").into());
                }
                if !self.player.has_output() {
                    return Err(tl!("Audio output is unavailable.").into());
                }
            }
            None
        };
        let audio = self.player.has_output() && trim.volume > 0.0 && audio_decodable;
        let spec = VoiceSpec { clip: trim, looping: false, duration, audio };
        self.player.tick(now);
        self.player.play(PREVIEW_KEY, Arc::as_ptr(bytes) as u64, bytes, spec, Some(played_start));
        if audio && !self.player.is_streaming() {
            if video.is_none() {
                self.player.stop(PREVIEW_KEY);
                return Err(tl!("Audio output failed to start, so the preview could not play.").into());
            }
            warning = Some("Video preview is running, but audio output failed to start.".into());
        }
        let audio_output = (audio && self.player.is_streaming()).then(|| self.player.output_failure_count());
        self.trim_preview = Some(TrimPreview { target, video, audio_output, warning });
        Ok(())
    }

    pub(crate) fn stop_trim_preview(&mut self) {
        self.trim_preview_failure = None;
        if self.trim_preview.take().is_some() {
            self.player.stop(PREVIEW_KEY);
        }
    }

    pub(super) fn trim_preview_has_video_feed(&self) -> bool {
        self.trim_preview.as_ref().is_some_and(|preview| preview.video.is_some())
    }

    pub(super) fn finish_ended_trim_preview(&mut self) {
        if let Some(status) =
            self.trim_preview.as_ref().and_then(|_| self.player.status(PREVIEW_KEY)).filter(|status| status.state == PlayState::Ended)
        {
            self.finish_trim_preview(status.error);
        }
    }

    fn finish_trim_preview(&mut self, track_error: Option<String>) {
        if let Some(mut preview) = self.trim_preview.take() {
            let failure = preview.take_failure(self.player.output_failure_count(), track_error);
            self.player.stop(PREVIEW_KEY);
            self.trim_preview_failure = failure.map(|failure| FinishedPreviewFailure { target: preview.target, error: failure.message(false) });
        }
    }

    pub(super) fn release_trim_preview_video(&mut self) -> Option<VideoFeed> {
        let preview = self.trim_preview.as_mut()?;
        let video = preview.video.take()?;
        preview.warning = Some("Video preview yielded its decoder to ordinary video playback.".into());
        Some(video.feed)
    }

    pub(crate) fn trim_preview_warning(&self) -> Option<String> {
        self.trim_preview.as_ref()?.warning.as_ref().map(PreviewMessage::localized)
    }

    pub(crate) fn trim_preview_frame(&mut self, ctx: &egui::Context, target: Option<&TrimTarget>) -> Result<TrimPreviewFrame, String> {
        if let Some(failure) = self.trim_preview_failure.take().filter(|failure| target == Some(&failure.target)) {
            return Err(failure.error.localized());
        }
        let Some(preview) = self.trim_preview.as_mut().filter(|preview| target == Some(&preview.target)) else {
            self.stop_trim_preview();
            return Ok(TrimPreviewFrame::Inactive);
        };
        let Some(status) = self.player.status(PREVIEW_KEY) else {
            self.stop_trim_preview();
            return Ok(TrimPreviewFrame::Inactive);
        };
        if status.state == PlayState::Ended {
            self.finish_trim_preview(status.error);
            return self.trim_preview_failure.take().map_or(Ok(TrimPreviewFrame::Inactive), |failure| Err(failure.error.localized()));
        }
        if let Some(failure) = preview.take_failure(self.player.output_failure_count(), status.error) {
            if preview.video.is_none() {
                self.stop_trim_preview();
                return Err(failure.message(false).localized());
            }
            preview.warning = Some(failure.message(true));
        }
        ctx.request_repaint_after(Duration::from_millis(20));
        let Some(video) = self.trim_preview.as_mut().and_then(|preview| preview.video.as_mut()) else {
            return Ok(TrimPreviewFrame::Playing);
        };
        if let Some(frame) = video.feed.frame_at(status.position)
            && video.frame.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &frame))
        {
            let image = egui::ColorImage::from_rgba_unmultiplied([frame.width as usize, frame.height as usize], &frame.rgba);
            if let Some(texture) = &mut video.texture {
                crate::textures::replace(ctx, texture, image);
            } else {
                video.texture = Some(crate::textures::upload(ctx, "trim video preview", image));
            }
            video.frame = Some(frame);
        }
        Ok(TrimPreviewFrame::Video(video.texture.as_ref().map(|texture| SizedTexture::new(texture.id(), texture.size_vec2()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn leaving_trim_preview_stops_only_the_preview_voice() {
        let mut host = MediaHost::new(None);
        let bytes = Arc::new(Vec::new());
        let spec = VoiceSpec { clip: ClipParams::default(), looping: false, duration: 1.0, audio: false };
        let ordinary = u64::from(u32::MAX);
        host.player.play(ordinary, 0, &bytes, spec, None);
        host.player.play(PREVIEW_KEY, 0, &bytes, spec, None);
        host.trim_preview = Some(TrimPreview {
            target: TrimTarget {
                document: 1,
                place: FilePlace::Slide(deckcraft_model::SlideId(1)),
                shape: ShapeId(u32::MAX),
                clip: MediaClip::default(),
                source: None,
            },
            video: None,
            audio_output: None,
            warning: None,
        });

        let frame = host.trim_preview_frame(&egui::Context::default(), None);

        assert!(matches!(frame, Ok(TrimPreviewFrame::Inactive)));
        assert!(host.player.status(ordinary).is_some());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }

    #[test]
    fn starting_a_show_stops_the_trim_preview_voice() {
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.wav", "audio/wav", vec![1]).expect("media");
        let clip = MediaClip { media, duration_ms: 1000, volume: 0.0, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(93_000), &clip, &doc);
        let state = deckcraft_engine::DocState::new(doc.clone(), None, "show cleanup".into());
        let mut session = deckcraft_engine::Session::new();
        session.add_document(state);
        let mut harness = crate::test_harness::harness(session, crate::Services::default());

        let trim = ClipParams { volume: 0.0, ..Default::default() };
        harness.state_mut().media.start_trim_preview(target, &doc, &clip, trim, 0.0).expect("preview starts");
        assert!(harness.state().media.has_trim_preview_voice());

        harness.state_mut().start_show(0, false);

        assert!(harness.state().show.is_some());
        assert!(!harness.state().media.has_trim_preview_voice());
    }

    #[test]
    fn trim_preview_rejects_an_empty_range_before_starting_a_voice() {
        let mut host = MediaHost::new(None);
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.wav", "audio/wav", vec![0]).expect("fixture media");
        let clip = MediaClip { media, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(10), &clip, &doc);
        let result = host.start_trim_preview(target, &doc, &clip, ClipParams::from_ms(800, 400, 0, 0, 1.0), 0.0);

        assert!(result.is_err_and(|error| error.contains("trim must leave")));
        assert!(host.trim_preview.is_none());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }

    #[test]
    fn trim_preview_uses_the_player_range_at_the_ten_millisecond_boundary() {
        let mut host = MediaHost::new(None);
        let mut doc = Presentation::default();
        let media = doc.add_media("short.wav", "audio/wav", vec![0]).expect("media");
        let clip = MediaClip { media, duration_ms: 100, volume: 0.0, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(10), &clip, &doc);
        let boundary = ClipParams::from_ms(5, 85, 0, 0, 0.0);
        assert_eq!(boundary.range(0.1), (0.0, 0.1), "the Player's range rounds this floating-point boundary back to the full clip");
        let rejected = host.start_trim_preview(target.clone(), &doc, &clip, boundary, 0.0);
        assert!(rejected.is_err_and(|error| error.contains("at least 0.01")));
        assert!(host.player.status(PREVIEW_KEY).is_none());

        let eleven_ms = ClipParams::from_ms(5, 84, 0, 0, 0.0);
        assert!(host.start_trim_preview(target, &doc, &clip, eleven_ms, 0.0).is_ok(), "the valid 11ms interval remains previewable");
    }

    #[test]
    fn silent_short_preview_starts_with_a_fresh_media_clock_after_idle() {
        let mut host = MediaHost::new(None);
        host.player.tick(1.0);
        let mut doc = Presentation::default();
        let media = doc.add_media("short.wav", "audio/wav", vec![0]).expect("media");
        let clip = MediaClip { media, duration_ms: 100, volume: 0.0, ..Default::default() };
        let bytes = doc.media(media).expect("media").data.clone();
        host.player.play(
            u64::from(u32::MAX),
            Arc::as_ptr(&bytes) as u64,
            &bytes,
            VoiceSpec { clip: ClipParams::default(), looping: false, duration: 5.0, audio: false },
            Some(0.0),
        );
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(10), &clip, &doc);

        host.start_trim_preview(target, &doc, &clip, ClipParams::from_ms(0, 0, 0, 0, 0.0), 10.0).expect("silent preview starts");
        host.player.tick(10.016);

        let status = host.player.status(PREVIEW_KEY).expect("preview voice remains active");
        assert!(status.position > 0.0 && status.position < 0.1, "short preview advanced to {}", status.position);
        assert_ne!(status.state, PlayState::Ended);
        let ordinary = host.player.status(u64::from(u32::MAX)).expect("ordinary voice remains active");
        assert!(ordinary.position > 0.0 && ordinary.position < 5.0, "ordinary playback continues at {}", ordinary.position);
        host.tick_clock(10.016);
        host.player.stop(u64::from(u32::MAX));
        host.stop_trim_preview();
        host.tick_clock(10.032);
        assert!(!host.needs_clock_wake(), "a player without an output needs no cleanup wake");
    }

    #[test]
    fn trim_preview_shares_the_video_decoder_cap_in_both_start_orders() {
        let bytes = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4").to_vec();
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.mp4", "video/mp4", bytes).expect("media");
        let clip = MediaClip { media, video: true, duration_ms: 1000, volume: 0.0, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(90_000), &clip, &doc);

        for preview_first in [false, true] {
            let mut host = MediaHost::new(None);
            host.set_document(Some(1));
            let regular_count = if preview_first { MAX_VIDEO_FEEDS - 1 } else { MAX_VIDEO_FEEDS };
            if preview_first {
                host.start_trim_preview(target.clone(), &doc, &clip, ClipParams::from_ms(0, 0, 0, 0, 0.0), 0.0).expect("preview takes one feed");
            }
            for index in 0..regular_count {
                host.play(1, &doc, ShapeId(1000 + index as u32), &clip, None, super::super::Owner::Editor);
            }
            let allocated =
                host.videos.values().filter(|video| video.feed.is_some()).count() + if host.trim_preview_has_video_feed() { 1 } else { 0 };
            assert_eq!(allocated, MAX_VIDEO_FEEDS, "preview_first={preview_first}");
            if !preview_first {
                assert!(
                    host.start_trim_preview(target.clone(), &doc, &clip, ClipParams::from_ms(0, 0, 0, 0, 0.0), 0.0).is_err(),
                    "preview cannot exceed the full ordinary decoder cap"
                );
            }
            let extra = ShapeId(2000);
            host.play(1, &doc, extra, &clip, None, super::super::Owner::Editor);
            if preview_first {
                assert!(host.videos.get(&extra).is_some_and(|video| video.feed.is_some()), "ordinary video receives priority");
                assert!(!host.trim_preview_has_video_feed(), "the preview yields its decoder");
                assert!(host.trim_preview_warning().is_some());
            } else {
                assert!(host.videos.get(&extra).is_some_and(|video| video.feed.is_none()), "all ordinary slots remain occupied");
            }
        }
    }

    #[test]
    fn unsupported_video_does_not_evict_a_valid_trim_preview_decoder() {
        let supported_bytes = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4").to_vec();
        let unsupported_bytes = include_bytes!("../../../media/tests/fixtures/clip-vp8.webm").to_vec();
        let mut doc = Presentation::default();
        let supported = doc.add_media("supported.mp4", "video/mp4", supported_bytes).expect("supported media");
        let unsupported = doc.add_media("unsupported.webm", "video/webm", unsupported_bytes).expect("unsupported media");
        let clip = MediaClip { media: supported, video: true, volume: 0.0, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(94_000), &clip, &doc);
        let mut host = MediaHost::new(None);
        host.set_document(Some(1));
        host.start_trim_preview(target, &doc, &clip, ClipParams::default(), 0.0).expect("preview gets the first decoder");
        for index in 0..MAX_VIDEO_FEEDS - 1 {
            host.play(1, &doc, ShapeId(4000 + index as u32), &clip, None, super::super::Owner::Editor);
        }
        assert!(host.trim_preview_has_video_feed());

        let unsupported_clip = MediaClip { media: unsupported, video: true, volume: 0.0, duration_ms: 1000, ..Default::default() };
        let id = ShapeId(40_000);
        host.play(1, &doc, id, &unsupported_clip, None, super::super::Owner::Editor);

        assert!(host.videos.get(&id).is_some_and(|video| video.feed.is_none()), "unsupported media retains ordinary audio-only fallback");
        assert!(host.trim_preview_has_video_feed(), "the unsupported video does not displace the valid preview decoder");
        assert_eq!(host.videos.values().filter(|video| video.feed.is_some()).count() + 1, MAX_VIDEO_FEEDS);
    }

    #[test]
    fn decoder_start_failure_keeps_trim_preview_until_replacement_is_ready() {
        let sample = include_bytes!("../../../media/tests/fixtures/clip-vp9.webm");
        let mut doc = Presentation::default();
        let media = doc.add_media("recording.webm", "video/webm", sample.to_vec()).unwrap();
        let bytes = &doc.media(media).unwrap().data;
        let headers = deckcraft_media::probe_headers(bytes).expect("known-good video headers");
        assert!(headers.video.is_some_and(|video| video.decodable && video.frames > 0));
        let clip = MediaClip { media, video: true, volume: 0.0, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(90_000), &clip, &doc);
        let mut host = MediaHost::new(None);
        host.set_document(Some(1));
        host.start_trim_preview(target, &doc, &clip, ClipParams::from_ms(0, 0, 0, 0, 0.0), 0.0).unwrap();
        for index in 0..MAX_VIDEO_FEEDS - 1 {
            host.play(1, &doc, ShapeId(5000 + index as u32), &clip, None, super::super::Owner::Editor);
        }

        let ordinary = ShapeId(40_000);
        let mut launch_attempted = false;
        let failed = host.admit_video_feed(ordinary, |_| {
            launch_attempted = true;
            Err(deckcraft_media::MediaError::Corrupt("fixture could not start the decoder worker".into()))
        });
        assert!(launch_attempted, "ordinary video reached the opener with all slots in use");
        assert!(failed.is_none());
        assert!(host.trim_preview_has_video_feed());
        assert!(host.trim_preview_warning().is_none());
        assert_eq!(host.videos.values().filter(|video| video.feed.is_some()).count() + 1, MAX_VIDEO_FEEDS);

        host.play(1, &doc, ordinary, &clip, None, super::super::Owner::Editor);
        assert!(!host.trim_preview_has_video_feed());
        assert_eq!(host.videos.values().filter(|video| video.feed.is_some()).count(), MAX_VIDEO_FEEDS);
        let feed = host.videos.get_mut(&ordinary).and_then(|video| video.feed.as_mut()).expect("ordinary video owns the released slot");
        assert!(feed.frame_at_blocking(0.0, Duration::from_secs(3)).is_some(), "the successor worker starts after the preview retires");
    }

    #[test]
    fn trim_preview_reclaims_an_ended_ordinary_decoder_before_denial() {
        let bytes = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4").to_vec();
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.mp4", "video/mp4", bytes).expect("media");
        let mut host = MediaHost::new(None);
        host.tick_clock(0.0);
        for index in 0..MAX_VIDEO_FEEDS {
            let clip = MediaClip { media, video: true, volume: 0.0, duration_ms: if index == 0 { 10 } else { 1000 }, ..Default::default() };
            host.play(1, &doc, ShapeId(3000 + index as u32), &clip, None, super::super::Owner::Editor);
        }
        host.tick_clock(0.02);
        assert_eq!(host.status(ShapeId(3000)).map(|status| status.state), Some(PlayState::Ended));
        let preview_clip = MediaClip { media, video: true, volume: 0.0, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(90_000), &preview_clip, &doc);

        host.start_trim_preview(target, &doc, &preview_clip, ClipParams::from_ms(0, 0, 0, 0, 0.0), 0.02).expect("reclaims the ended decoder");

        assert!(host.trim_preview_has_video_feed());
        assert!(host.videos.get(&ShapeId(3000)).is_some_and(|video| video.feed.is_none()));
        assert_eq!(host.videos.values().filter(|video| video.feed.is_some()).count() + 1, MAX_VIDEO_FEEDS);
    }

    #[test]
    fn trim_preview_uses_decodable_audio_when_video_codec_is_unsupported() {
        struct FakeOutput;
        impl deckcraft_media::AudioOut for FakeOutput {
            fn start(&mut self, _fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
                Ok(())
            }
            fn stop(&mut self) {}
        }

        let bytes = include_bytes!("../../../media/tests/fixtures/clip-vp8.webm").to_vec();
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.webm", "video/webm", bytes).expect("media");
        let clip = MediaClip { media, video: true, volume: 1.0, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(91_000), &clip, &doc);
        let mut host = MediaHost::new(Some(Box::new(FakeOutput)));

        host.start_trim_preview(target, &doc, &clip, ClipParams::default(), 0.0).expect("audio preview remains available");

        assert!(host.trim_preview.is_some());
        assert!(!host.trim_preview_has_video_feed());
        assert!(host.trim_preview_warning().is_some_and(|warning| warning.contains("Playing audio only")));
        assert!(host.player.status(PREVIEW_KEY).is_some());

        let warning = host.trim_preview_warning().unwrap();
        let detail = warning.strip_prefix("Video preview is unavailable (").unwrap().strip_suffix("). Playing audio only.").unwrap();
        let previous = crate::i18n::current();
        let de = crate::i18n::fixture_lang(
            "de",
            "@id\tlanguage.name\tDeutsch\n\tVideo preview is unavailable ({error}). Playing audio only.\tNur Audio. Videovorschau nicht verfügbar: {error}\n",
        );
        crate::i18n::set_current(de);
        let translated = host.trim_preview_warning();
        crate::i18n::set_current(previous);
        assert_eq!(translated, Some(format!("Nur Audio. Videovorschau nicht verfügbar: {detail}")));
    }

    struct DisconnectOutput(Arc<AtomicBool>);
    impl deckcraft_media::AudioOut for DisconnectOutput {
        fn start(&mut self, _fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
            Ok(())
        }
        fn stop(&mut self) {}
        fn failure(&mut self) -> Option<String> {
            self.0.swap(false, Ordering::Relaxed).then(|| "fixture disconnected".into())
        }
    }

    #[test]
    fn trim_preview_handles_active_output_loss_without_stopping_ordinary_playback() {
        for (video, audible) in [(false, true), (true, true), (false, false), (true, false)] {
            let disconnected = Arc::new(AtomicBool::new(false));
            let mut host = MediaHost::new(Some(Box::new(DisconnectOutput(disconnected.clone()))));
            let (name, mime, bytes): (_, _, &[u8]) = if video {
                ("clip.mp4", "video/mp4", include_bytes!("../../../media/tests/fixtures/clip-h264.mp4"))
            } else {
                ("tone.ogg", "audio/ogg", include_bytes!("../../../media/tests/fixtures/tone.ogg"))
            };
            let mut doc = Presentation::default();
            let media = doc.add_media(name, mime, bytes.to_vec()).unwrap();
            let volume = if audible { 1.0 } else { 0.0 };
            let clip = MediaClip { media, video, duration_ms: 1000, volume: f64::from(volume), ..Default::default() };
            let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(10), &clip, &doc);
            let trim = ClipParams { volume, ..Default::default() };
            host.start_trim_preview(target.clone(), &doc, &clip, trim, 0.0).expect("preview starts with the output available");
            assert!(host.player.is_streaming());

            disconnected.store(true, Ordering::Relaxed);
            host.tick_clock(0.01);
            assert!(!host.player.is_streaming());

            // An ordinary voice can reopen the device before the dialog observes the interruption.
            let ordinary = 41;
            let data = &doc.media(media).unwrap().data;
            host.player.play(ordinary, Arc::as_ptr(data) as u64, data, VoiceSpec { clip: trim, audio: false, looping: false, duration: 1.0 }, None);
            assert!(host.player.is_streaming());
            let frame = host.trim_preview_frame(&egui::Context::default(), Some(&target));

            match (video, audible) {
                (false, true) => {
                    assert!(frame.is_err_and(|error| error.contains("Audio output stopped")));
                    assert!(host.player.status(PREVIEW_KEY).is_none());
                }
                (true, true) => {
                    assert!(matches!(frame, Ok(TrimPreviewFrame::Video(_))));
                    assert!(host.trim_preview_warning().is_some_and(|warning| warning.contains("Audio output stopped")));
                }
                (true, false) => {
                    assert!(matches!(frame, Ok(TrimPreviewFrame::Video(_))));
                    assert!(host.trim_preview_warning().is_none());
                }
                (false, false) => {
                    assert!(matches!(frame, Ok(TrimPreviewFrame::Playing)));
                    assert!(host.trim_preview_warning().is_none());
                }
            }
            assert_eq!(host.player.status(ordinary).map(|status| status.state), Some(PlayState::Playing));
        }
    }

    #[test]
    fn completed_trim_preview_reports_output_failure_once_after_releasing_playback() {
        for (video, audible, dismiss) in [(false, true, false), (true, true, false), (true, false, false), (true, true, true)] {
            let disconnected = Arc::new(AtomicBool::new(false));
            let mut host = MediaHost::new(Some(Box::new(DisconnectOutput(disconnected.clone()))));
            let (name, mime, bytes): (_, _, &[u8]) = if video {
                ("clip.mp4", "video/mp4", include_bytes!("../../../media/tests/fixtures/clip-h264.mp4"))
            } else {
                ("tone.ogg", "audio/ogg", include_bytes!("../../../media/tests/fixtures/tone.ogg"))
            };
            let mut doc = Presentation::default();
            let media = doc.add_media(name, mime, bytes.to_vec()).unwrap();
            let volume = if audible { 1.0 } else { 0.0 };
            let clip = MediaClip { media, video, duration_ms: 100, volume: f64::from(volume), ..Default::default() };
            let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(10), &clip, &doc);
            let trim = ClipParams { volume, ..Default::default() };
            host.start_trim_preview(target.clone(), &doc, &clip, trim, 0.0).expect("preview starts with the output available");
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while host.player.status(PREVIEW_KEY).is_some_and(|status| status.state == PlayState::Loading) {
                assert!(std::time::Instant::now() < deadline, "fixture audio decoder started");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(host.player.status(PREVIEW_KEY).map(|status| status.state), Some(PlayState::Playing));
            assert!(host.player.is_streaming());
            assert_eq!(host.trim_preview_has_video_feed(), video);
            host.player.seek(PREVIEW_KEY, 0.09);

            let ordinary = 41;
            let data = &doc.media(media).unwrap().data;
            host.player.play(ordinary, Arc::as_ptr(data) as u64, data, VoiceSpec { clip: trim, audio: false, looping: false, duration: 1.0 }, None);
            disconnected.store(true, Ordering::Relaxed);
            host.tick_clock(0.02);
            assert!(!host.player.is_streaming());
            assert!(!host.has_trim_preview_voice(), "the silent clock finished the voice on the disconnect tick");
            assert!(!host.trim_preview_has_video_feed());
            assert_eq!(host.player.status(ordinary).map(|status| status.state), Some(PlayState::Playing));
            assert!(!host.needs_clock_wake(), "pending feedback does not keep playback awake");

            if dismiss {
                host.stop_trim_preview();
            }
            let ctx = egui::Context::default();
            let frame = host.trim_preview_frame(&ctx, Some(&target));
            if audible && !dismiss {
                assert_eq!(frame.err().as_deref(), Some("Audio output stopped during the preview."));
            } else {
                assert!(matches!(frame, Ok(TrimPreviewFrame::Inactive)));
            }
            assert!(matches!(host.trim_preview_frame(&ctx, Some(&target)), Ok(TrimPreviewFrame::Inactive)));
        }
    }

    #[test]
    fn trim_preview_reports_audio_output_start_failure() {
        struct FailedOutput;
        impl deckcraft_media::AudioOut for FailedOutput {
            fn start(&mut self, _fill: Box<dyn FnMut(&mut [f32], usize, u32) + Send>) -> Result<(), String> {
                Err("fixture start failure".into())
            }
            fn stop(&mut self) {}
        }

        let mut host = MediaHost::new(Some(Box::new(FailedOutput)));
        let mut doc = Presentation::default();
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.ogg").to_vec();
        let media = doc.add_media("tone.ogg", "audio/ogg", bytes).expect("media");
        let clip = MediaClip { media, volume: 1.0, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget::capture(1, FilePlace::Slide(doc.slides[0].id), ShapeId(92_000), &clip, &doc);

        let result = host.start_trim_preview(target, &doc, &clip, ClipParams::default(), 0.0);

        assert!(result.is_err_and(|error| error.contains("Audio output failed to start")));
        assert!(host.trim_preview.is_none());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }
}
