//! Export-only audio compatibility for PowerPoint, which can report embedded FLAC as zero-length.

use std::collections::HashSet;
use std::sync::Arc;

use craft_audio::pcm_export::{self, PcmContainer, SampleFormat};

use crate::PptxError;

// Budget the additional WAV bytes over the entire export, independently of the package's ZIP limit.
const MAX_CONVERTED_AUDIO: usize = 64 << 20;

pub(crate) fn convert_embedded_flac(presentation: &mut craft_pptx::Presentation) -> Result<(), PptxError> {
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

    let mut remaining = MAX_CONVERTED_AUDIO;
    for item in &mut presentation.media {
        // The package writer uses the first item with an ID and shares one part across its references.
        if !audio_ids.remove(&item.id) || !is_embedded_flac(item) {
            continue;
        }
        let wav = flac_as_wav(&item.data, remaining)
            .map_err(|e| PptxError::Write(format!("could not convert embedded FLAC '{}' to WAV: {e}", item.name)))?;
        remaining -= wav.len();
        let stem = item.name.rsplit_once('.').map_or(item.name.as_str(), |(stem, _)| stem);
        item.name = format!("{stem}.wav");
        item.content_type = "audio/wav".into();
        item.data = Arc::new(wav);
    }
    Ok(())
}

fn is_embedded_flac(item: &craft_pptx::MediaItem) -> bool {
    // The writer uses a link only when there are no bytes. An empty item without a link is
    // still an embedded asset, so a reference to it must fail rather than disappear.
    (!item.data.is_empty() || item.link.is_none())
        && (item.data.starts_with(b"fLaC")
            || item.content_type.eq_ignore_ascii_case("audio/flac")
            || item.content_type.eq_ignore_ascii_case("audio/x-flac"))
}

fn flac_as_wav(data: &[u8], byte_budget: usize) -> Result<Vec<u8>, String> {
    let too_large = || "converted audio exceeds the PPTX FLAC conversion size limit".to_string();
    if data.is_empty() {
        return Err("FLAC has no audio data".into());
    }
    if data.len() as u64 > craft_pptx::MAX_PART {
        return Err("FLAC exceeds the PPTX part size limit".into());
    }
    // Even the smallest supported PCM word takes two output bytes. The decoder checks its
    // sample-value allowance as it goes, including for streams with no declared length.
    let decoded = craft_audio::flac::decode_with_limit(data, (byte_budget / 2) as u64).map_err(|e| match e {
        craft_audio::flac::DecodeError::TooLarge => too_large(),
        _ => e.to_string(),
    })?;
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
        return Err(too_large());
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
    Ok(wav)
}

#[cfg(test)]
mod tests {
    #[test]
    fn export_rejects_flac_over_a_small_conversion_budget() {
        let flac = include_bytes!("../../media/tests/fixtures/tone.flac");
        let error = super::flac_as_wav(flac, 64).expect_err("the tone needs more than 64 converted bytes");
        assert!(error.contains("conversion size limit"), "{error}");
    }
}
