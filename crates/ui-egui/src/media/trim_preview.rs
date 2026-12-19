use std::sync::Arc;
use std::time::Duration;

use deckcraft_media::{ClipParams, Frame, PlayState, VideoFeed, VoiceSpec};
use deckcraft_model::{MediaClip, MediaId, Presentation, ShapeId};
use egui::load::SizedTexture;

use super::MediaHost;
use crate::FilePlace;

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
    pub media: MediaId,
    pub(crate) source: Option<Arc<Vec<u8>>>,
}

impl PartialEq for TrimTarget {
    fn eq(&self, other: &Self) -> bool {
        self.document == other.document
            && self.place == other.place
            && self.shape == other.shape
            && self.media == other.media
            && match (&self.source, &other.source) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for TrimTarget {}

impl TrimTarget {
    pub(crate) fn matches(&self, document: u64, place: FilePlace, shape: ShapeId, clip: &MediaClip, doc: &Presentation) -> bool {
        self.document == document
            && self.place == place
            && self.shape == shape
            && self.media == clip.media
            && match (&self.source, doc.media(clip.media)) {
                (Some(source), Some(item)) => Arc::ptr_eq(source, &item.data),
                (None, None) => true,
                _ => false,
            }
    }
}

pub(super) struct TrimPreview {
    target: TrimTarget,
    video: Option<PreviewVideo>,
    warning: Option<String>,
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
        let item =
            doc.media(clip.media).filter(|item| !item.data.is_empty()).ok_or_else(|| "The clip has no media available to preview.".to_owned())?;
        let bytes = &item.data;
        let duration = if clip.duration_ms > 0 { f64::from(clip.duration_ms) / 1000.0 } else { self.duration_of(bytes) };
        if !duration.is_finite() || duration <= 0.0 {
            return Err("DeckCraft couldn't determine the clip's duration.".into());
        }
        let (played_start, played_end) = trim.range(duration);
        if (trim.trim_start > 0.0 || trim.trim_end > 0.0) && played_start == 0.0 && played_end == duration {
            return Err("The trim must leave at least 0.01 seconds to play.".into());
        }
        let info = deckcraft_media::probe(bytes).ok();
        let audio_decodable = info.as_ref().and_then(|info| info.audio.as_ref()).is_some_and(|audio| audio.decodable);
        let mut warning = None;
        let video = if clip.video {
            let feed = self.reserve_video_slot(None, false).then(|| VideoFeed::new(Arc::clone(bytes))).transpose();
            match feed {
                Ok(Some(mut feed)) => {
                    feed.seek(played_start);
                    if trim.volume > 0.0 {
                        if !audio_decodable {
                            warning = Some("Video preview is available, but this clip has no decodable audio track.".to_owned());
                        } else if !self.player.has_output() {
                            warning = Some("Video preview is silent because audio output is unavailable.".to_owned());
                        }
                    }
                    Some(PreviewVideo { feed, frame: None, texture: None })
                }
                Ok(None) => {
                    if trim.volume > 0.0 && audio_decodable && self.player.has_output() {
                        warning = Some("Video preview is unavailable at the decoder limit. Playing audio only.".to_owned());
                        None
                    } else {
                        return Err("Stop another video before previewing this one.".into());
                    }
                }
                Err(error) => {
                    if trim.volume > 0.0 && audio_decodable && self.player.has_output() {
                        warning = Some(format!("Video preview is unavailable ({error}). Playing audio only."));
                        None
                    } else if trim.volume > 0.0 && audio_decodable {
                        return Err(format!("Video preview is unavailable ({error}), and audio output is unavailable."));
                    } else {
                        return Err(error.to_string());
                    }
                }
            }
        } else {
            if trim.volume > 0.0 {
                if !audio_decodable {
                    return Err("DeckCraft couldn't decode audio for preview.".into());
                }
                if !self.player.has_output() {
                    return Err("Audio output is unavailable.".into());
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
                return Err("Audio output failed to start, so the preview could not play.".into());
            }
            warning = Some("Video preview is running, but audio output failed to start.".to_owned());
        }
        self.trim_preview = Some(TrimPreview { target, video, warning });
        Ok(())
    }

    pub(crate) fn stop_trim_preview(&mut self) {
        if self.trim_preview.take().is_some() {
            self.player.stop(PREVIEW_KEY);
        }
    }

    pub(super) fn trim_preview_has_video_feed(&self) -> bool {
        self.trim_preview.as_ref().is_some_and(|preview| preview.video.is_some())
    }

    pub(super) fn trim_preview_ended(&self) -> bool {
        self.trim_preview.is_some() && self.player.status(PREVIEW_KEY).is_some_and(|status| status.state == PlayState::Ended)
    }

    pub(super) fn release_trim_preview_video(&mut self) -> bool {
        let Some(preview) = self.trim_preview.as_mut() else { return false };
        if preview.video.take().is_none() {
            return false;
        }
        preview.warning = Some("Video preview yielded its decoder to ordinary video playback.".to_owned());
        true
    }

    pub(crate) fn trim_preview_warning(&self) -> Option<&str> {
        self.trim_preview.as_ref().and_then(|preview| preview.warning.as_deref())
    }

    pub(crate) fn trim_preview_frame(&mut self, ctx: &egui::Context, target: Option<&TrimTarget>) -> Result<TrimPreviewFrame, String> {
        let valid = self.trim_preview.as_ref().is_some_and(|preview| target == Some(&preview.target));
        let status = valid.then(|| self.player.status(PREVIEW_KEY)).flatten();
        let Some(status) = status else {
            self.stop_trim_preview();
            return Ok(TrimPreviewFrame::Inactive);
        };
        if let Some(error) = status.error {
            if self.trim_preview.as_ref().is_some_and(|preview| preview.video.is_none()) {
                self.stop_trim_preview();
                return Err(error);
            }
            if let Some(preview) = self.trim_preview.as_mut() {
                preview.warning = Some(format!("Video preview continues without audio because the track failed: {error}"));
            }
        }
        if status.state == PlayState::Ended {
            self.stop_trim_preview();
            return Ok(TrimPreviewFrame::Inactive);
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
    use crate::media::MAX_VIDEO_FEEDS;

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
                media: MediaId(0),
                source: None,
            },
            video: None,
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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(93_000),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };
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
        let target = TrimTarget { document: 1, place: FilePlace::Slide(doc.slides[0].id), shape: ShapeId(10), media: MediaId(0), source: None };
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
        let target = TrimTarget { document: 1, place: FilePlace::Slide(doc.slides[0].id), shape: ShapeId(10), media, source: None };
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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(10),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };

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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(90_000),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };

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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(94_000),
            media: supported,
            source: Some(doc.media(supported).expect("supported item").data.clone()),
        };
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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(90_000),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };
        let preview_clip = MediaClip { media, video: true, volume: 0.0, duration_ms: 1000, ..Default::default() };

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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(91_000),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };
        let mut host = MediaHost::new(Some(Box::new(FakeOutput)));

        host.start_trim_preview(target, &doc, &clip, ClipParams::default(), 0.0).expect("audio preview remains available");

        assert!(host.trim_preview.is_some());
        assert!(!host.trim_preview_has_video_feed());
        assert!(host.trim_preview_warning().is_some_and(|warning| warning.contains("Playing audio only")));
        assert!(host.player.status(PREVIEW_KEY).is_some());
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
        let target = TrimTarget {
            document: 1,
            place: FilePlace::Slide(doc.slides[0].id),
            shape: ShapeId(92_000),
            media,
            source: Some(doc.media(media).expect("media").data.clone()),
        };

        let result = host.start_trim_preview(target, &doc, &clip, ClipParams::default(), 0.0);

        assert!(result.is_err_and(|error| error.contains("Audio output failed to start")));
        assert!(host.trim_preview.is_none());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }
}
