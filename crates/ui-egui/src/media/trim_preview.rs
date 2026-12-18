use std::sync::Arc;
use std::time::Duration;

use deckcraft_media::{ClipParams, Frame, PlayState, VideoFeed, VoiceSpec};
use deckcraft_model::{MediaClip, MediaId, Presentation, ShapeId};
use egui::load::SizedTexture;

use super::{MAX_VIDEO_FEEDS, MediaHost};

// Ordinary voices use keys derived from u32 shape IDs.
const PREVIEW_KEY: u64 = u64::MAX;

#[derive(Clone)]
pub(crate) struct TrimTarget {
    pub document: u64,
    pub shape: ShapeId,
    pub media: MediaId,
    pub(crate) source: Option<Arc<Vec<u8>>>,
}

impl PartialEq for TrimTarget {
    fn eq(&self, other: &Self) -> bool {
        self.document == other.document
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
    pub(crate) fn matches(&self, document: u64, shape: ShapeId, clip: &MediaClip, doc: &Presentation) -> bool {
        self.document == document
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
    pub(crate) fn start_trim_preview(&mut self, target: TrimTarget, doc: &Presentation, clip: &MediaClip, trim: ClipParams) -> Result<(), String> {
        self.stop_trim_preview();
        let item =
            doc.media(clip.media).filter(|item| !item.data.is_empty()).ok_or_else(|| "The clip has no media available to preview.".to_owned())?;
        let bytes = &item.data;
        let duration = if clip.duration_ms > 0 { f64::from(clip.duration_ms) / 1000.0 } else { self.duration_of(bytes) };
        if !duration.is_finite() || duration <= 0.0 {
            return Err("DeckCraft couldn't determine the clip's duration.".into());
        }
        if trim.trim_start + trim.trim_end > duration - 0.01 {
            return Err("The trim must leave at least 0.01 seconds to play.".into());
        }
        let video = if clip.video {
            if self.videos.values().filter(|video| video.feed.is_some()).count() >= MAX_VIDEO_FEEDS {
                return Err("Stop another video before previewing this one.".into());
            }
            let mut feed = VideoFeed::new(Arc::clone(bytes)).map_err(|error| error.to_string())?;
            feed.seek(trim.trim_start);
            Some(PreviewVideo { feed, frame: None, texture: None })
        } else {
            if !self.player.has_output() {
                return Err("Audio output is unavailable.".into());
            }
            None
        };
        let audio = self.player.has_output() && trim.volume > 0.0;
        let spec = VoiceSpec { clip: trim, looping: false, duration, audio };
        self.player.play(PREVIEW_KEY, Arc::as_ptr(bytes) as u64, bytes, spec, Some(trim.trim_start));
        self.trim_preview = Some(TrimPreview { target, video });
        Ok(())
    }

    pub(crate) fn stop_trim_preview(&mut self) {
        if self.trim_preview.take().is_some() {
            self.player.stop(PREVIEW_KEY);
        }
    }

    pub(crate) fn trim_preview_active(&self) -> bool {
        self.trim_preview.is_some()
    }

    pub(crate) fn trim_preview_frame(&mut self, ctx: &egui::Context, target: Option<&TrimTarget>) -> Result<TrimPreviewFrame, String> {
        let valid = self.trim_preview.as_ref().is_some_and(|preview| target == Some(&preview.target));
        let status = valid.then(|| self.player.status(PREVIEW_KEY)).flatten();
        let Some(status) = status else {
            self.stop_trim_preview();
            return Ok(TrimPreviewFrame::Inactive);
        };
        if self.trim_preview.as_ref().is_some_and(|preview| preview.video.is_none())
            && let Some(error) = status.error
        {
            self.stop_trim_preview();
            return Err(error);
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

    #[test]
    fn leaving_trim_preview_stops_only_the_preview_voice() {
        let mut host = MediaHost::new(None);
        let bytes = Arc::new(Vec::new());
        let spec = VoiceSpec { clip: ClipParams::default(), looping: false, duration: 1.0, audio: false };
        let ordinary = u64::from(u32::MAX);
        host.player.play(ordinary, 0, &bytes, spec, None);
        host.player.play(PREVIEW_KEY, 0, &bytes, spec, None);
        host.trim_preview =
            Some(TrimPreview { target: TrimTarget { document: 1, shape: ShapeId(u32::MAX), media: MediaId(0), source: None }, video: None });

        let frame = host.trim_preview_frame(&egui::Context::default(), None);

        assert!(matches!(frame, Ok(TrimPreviewFrame::Inactive)));
        assert!(host.player.status(ordinary).is_some());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }

    #[test]
    fn trim_preview_rejects_an_empty_range_before_starting_a_voice() {
        let mut host = MediaHost::new(None);
        let mut doc = Presentation::default();
        let media = doc.add_media("clip.wav", "audio/wav", vec![0]).expect("fixture media");
        let clip = MediaClip { media, duration_ms: 1000, ..Default::default() };
        let target = TrimTarget { document: 1, shape: ShapeId(10), media: MediaId(0), source: None };
        let result = host.start_trim_preview(target, &doc, &clip, ClipParams::from_ms(800, 400, 0, 0, 1.0));

        assert!(result.is_err_and(|error| error.contains("trim must leave")));
        assert!(!host.trim_preview_active());
        assert!(host.player.status(PREVIEW_KEY).is_none());
    }
}
