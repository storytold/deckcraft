//! Export-only audio compatibility for PowerPoint, which can report embedded FLAC as zero-length.

use std::collections::HashSet;
use std::sync::Arc;

use craft_audio::pcm_export::{self, PcmContainer, SampleFormat};

use crate::PptxError;

// Budget the additional WAV bytes over the entire export, independently of the package's ZIP limit.
const MAX_CONVERTED_AUDIO: usize = 64 << 20;

pub(crate) fn convert_embedded_flac(presentation: &mut craft_pptx::Presentation) -> Result<(), PptxError> {
    convert_within_budget(presentation, MAX_CONVERTED_AUDIO)
}

// Audio that would push the export past the budget keeps its original FLAC bytes, so a deck with
// a lot of audio still saves.
fn convert_within_budget(presentation: &mut craft_pptx::Presentation, budget: usize) -> Result<(), PptxError> {
    if !presentation.media.iter().any(is_embedded_flac) {
        return Ok(());
    }

    let mut audio_ids: HashSet<_> = presentation.slides.iter().filter_map(|slide| slide.transition.as_ref()?.sound).collect();
    let mut collect_audio = |shapes: &[craft_pptx::Shape]| {
        craft_pptx::walk(shapes, &mut |shape, _| {
            if let craft_pptx::ShapeKind::Media(clip) = &shape.kind
                && !clip.video
            {
                audio_ids.insert(clip.media);
            }
        });
    };
    for slide in &presentation.slides {
        collect_audio(&slide.shapes);
    }
    for master in presentation.masters.iter().chain(&presentation.notes_master).chain(&presentation.handout_master) {
        collect_audio(&master.shapes);
        for layout in &master.layouts {
            collect_audio(&layout.shapes);
        }
    }

    let mut remaining = budget;
    for item in &mut presentation.media {
        // The package writer uses the first item with an ID and shares one part across its references.
        if !audio_ids.remove(&item.id) || !is_embedded_flac(item) {
            continue;
        }
        let Some(wav) = flac_as_wav(&item.data, remaining)
            .map_err(|e| PptxError::Write(format!("could not convert embedded FLAC '{}' to WAV: {e}", item.name)))?
        else {
            continue;
        };
        remaining -= wav.len();
        let stem = item.name.rsplit_once('.').map_or(item.name.as_str(), |(stem, _)| stem);
        item.name = format!("{stem}.wav");
        item.content_type = "audio/wav".into();
        item.data = Arc::new(wav);
    }
    Ok(())
}

fn is_embedded_flac(item: &craft_pptx::MediaItem) -> bool {
    // An empty item has nothing to convert; the writer leaves it as it always has, so a repaired
    // deck with an empty clip still saves.
    !item.data.is_empty()
        && (item.data.starts_with(b"fLaC")
            || item.content_type.eq_ignore_ascii_case("audio/flac")
            || item.content_type.eq_ignore_ascii_case("audio/x-flac"))
}

/// The WAV copy of `data`, or `None` when it does not fit in `byte_budget`.
fn flac_as_wav(data: &[u8], byte_budget: usize) -> Result<Option<Vec<u8>>, String> {
    if data.len() as u64 > craft_pptx::MAX_PART {
        return Err("FLAC exceeds the PPTX part size limit".into());
    }
    // Even the smallest supported PCM word takes two output bytes. The decoder checks its
    // sample-value allowance as it goes, including for streams with no declared length.
    let decoded = craft_audio::flac::decode_with_limit(data, (byte_budget / 2) as u64).map_err(|e| match e {
        craft_audio::flac::DecodeError::TooLarge => None,
        _ => Some(e.to_string()),
    });
    let decoded = match decoded {
        Ok(decoded) => decoded,
        Err(None) => return Ok(None),
        Err(Some(e)) => return Err(e),
    };
    let frames = decoded.channels.first().map_or(0, Vec::len);
    if frames == 0 {
        return Err("FLAC has no audio samples".into());
    }
    let format = match decoded.info.bits_per_sample {
        0..=16 => SampleFormat::Int16,
        17..=24 => SampleFormat::Int24,
        _ => SampleFormat::Int32,
    };
    let channels = u16::from(decoded.info.channels);
    let width = format.bytes();
    let mut wav = pcm_export::header(PcmContainer::Wav, channels, decoded.info.sample_rate, format, frames as u64)?;
    let pad = pcm_export::pad(frames as u64, channels, format);
    let data_len = frames * usize::from(channels) * width;
    if wav.len() + data_len + pad.len() > byte_budget {
        return Ok(None);
    }
    // Widen losslessly and interleave in channel order. Converting to floating point here
    // would round low bits in high-resolution integer sources.
    let shift = format.bits() - u16::from(decoded.info.bits_per_sample);
    wav.reserve_exact(data_len + pad.len());
    for frame in 0..frames {
        for samples in &decoded.channels {
            wav.extend_from_slice(&(samples[frame] << shift).to_le_bytes()[..width]);
        }
    }
    wav.extend_from_slice(pad);
    Ok(Some(wav))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    const TONE: &[u8] = include_bytes!("../../media/tests/fixtures/tone.flac");

    fn presentation_with_tone() -> craft_pptx::Presentation {
        let id = craft_pptx::MediaId(1);
        let mut p = craft_pptx::Presentation::default();
        p.media.push(craft_pptx::MediaItem {
            id,
            name: "tone.flac".into(),
            content_type: "audio/flac".into(),
            data: Arc::new(TONE.to_vec()),
            ..Default::default()
        });
        p.slides.push(Arc::new(craft_pptx::Slide {
            transition: Some(craft_pptx::anim::Transition { sound: Some(id), ..Default::default() }),
            ..Default::default()
        }));
        p
    }

    #[test]
    fn export_rejects_flac_over_a_small_conversion_budget() {
        assert_eq!(super::flac_as_wav(TONE, 64), Ok(None));
        assert!(super::flac_as_wav(TONE, super::MAX_CONVERTED_AUDIO).expect("convertible").is_some());
    }

    #[test]
    fn export_keeps_the_flac_bytes_over_the_conversion_budget() {
        let mut over = presentation_with_tone();
        super::convert_within_budget(&mut over, 64).expect("over budget is not an error");
        assert_eq!(over.media[0].name, "tone.flac");
        assert_eq!(over.media[0].data.as_slice(), TONE);

        let mut within = presentation_with_tone();
        super::convert_within_budget(&mut within, super::MAX_CONVERTED_AUDIO).expect("within budget");
        assert_eq!(within.media[0].name, "tone.wav");
        assert_eq!(within.media[0].content_type, "audio/wav");
    }
}
