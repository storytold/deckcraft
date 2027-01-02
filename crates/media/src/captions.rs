//! Offline SRT and WebVTT tracks for embedded clips.

use craft_captions::{Cue, Format, TICKS_PER_SECOND, Tick};

/// The formats DeckCraft accepts for attached captions.
pub fn format_for_name(name: &str) -> Option<Format> {
    let (_, extension) = name.rsplit_once('.')?;
    match extension.to_ascii_lowercase().as_str() {
        "srt" => Some(Format::Srt),
        "vtt" => Some(Format::WebVtt),
        _ => None,
    }
}

/// A parsed track with a time index for repeated playback queries, including overlaps.
pub struct Track {
    cues: Vec<Cue>,
    latest_ends: Vec<Tick>,
    pub warnings: Vec<String>,
}

impl Track {
    pub fn parse(bytes: &[u8], name: &str) -> Result<Self, String> {
        let format = format_for_name(name).ok_or("Choose an SRT or WebVTT caption file")?;
        let document = craft_captions::parse(bytes, format).map_err(|error| error.to_string())?;
        let mut cues = document.cues;
        for cue in &mut cues {
            let text = craft_captions::plain_text(&cue.text);
            cue.text = match &cue.speaker {
                Some(speaker) if !text.trim().is_empty() => format!("{speaker}: {text}"),
                _ => text,
            };
        }
        cues.retain(|cue| cue.end > cue.start && !cue.text.trim().is_empty());
        if cues.is_empty() {
            return Err("The caption file has no readable timed text".into());
        }
        cues.sort_by_key(|cue| cue.start);
        let mut latest = Tick::ZERO;
        let latest_ends = cues
            .iter()
            .map(|cue| {
                latest = latest.max(cue.end);
                latest
            })
            .collect();
        Ok(Self { cues, latest_ends, warnings: document.warnings })
    }

    pub fn cue_count(&self) -> usize {
        self.cues.len()
    }

    /// Active text at a position in the original media, in seconds (before trim offsets).
    pub fn at(&self, seconds: f64) -> impl Iterator<Item = &str> {
        let tick = Tick((seconds * TICKS_PER_SECOND as f64).round() as i64);
        let start = self.latest_ends.partition_point(|end| *end <= tick);
        let end = self.cues.partition_point(|cue| cue.start <= tick);
        self.cues[start.min(end)..end].iter().filter(move |cue| tick < cue.end).map(|cue| cue.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Track;

    #[test]
    fn overlapping_cues_end_independently_and_seek_backward() {
        // Original synthetic WebVTT text, with overlapping intervals in file order.
        let bytes = b"WEBVTT\n\n00:01.000 --> 00:04.000\nLong\n\n00:02.000 --> 00:03.000\nShort\n";
        let track = Track::parse(bytes, "overlap.vtt").unwrap();
        assert_eq!(track.at(2.5).collect::<Vec<_>>(), ["Long", "Short"]);
        assert_eq!(track.at(3.0).collect::<Vec<_>>(), ["Long"]);
        assert_eq!(track.at(4.0).next(), None);
        assert_eq!(track.at(2.5).collect::<Vec<_>>(), ["Long", "Short"]);
    }
}
