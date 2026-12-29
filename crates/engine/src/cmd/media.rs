//! Media playback (Playback tab, the media control bar, agents): play / pause / stop / seek are
//! requests the UI host carries out with its player ([`crate::UiRequest::Media`]); the host reports
//! back through [`Session::media_status`], which `media.info` returns with the probe.

use deckcraft_media::captions::Track;
use deckcraft_model::{MediaClip, MediaId, Presentation, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, bool_param, cmd, edit_shapes, has_doc, targets};
use crate::{EngineError, MediaStatus, Result, Session, UiRequest};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "media.play", "Play", ["Playback", "Preview"], Some("Alt+P"), "{id?, from?: ms}", has_doc, play),
        cmd!(noundo "media.pause", "Pause", ["Playback", "Preview"], None, "{id?}", has_doc, pause),
        cmd!(noundo "media.toggle", "Play/Pause", [], None, "{id?}", has_doc, toggle),
        cmd!(noundo "media.stop", "Stop", ["Playback", "Preview"], None, "{id?}", has_doc, stop),
        cmd!(noundo "media.seek", "Seek", [], None, "{id?, ms}", has_doc, seek),
        cmd!(
            query "media.info",
            "Media Info",
            [],
            None,
            "{id?} → {id, name, contentType, bytes, durationMs, video, width, height, probe: {container, audio?, video?}, options, status?}",
            has_doc,
            info
        ),
        cmd!(
            "media.posterFrame",
            "Poster Frame",
            ["Video Format", "Adjust"],
            None,
            "{id?, ms?: frame time (default: current position)}",
            has_doc,
            poster_frame
        ),
        cmd!(
            "media.captions.attach",
            "Attach Caption File",
            [],
            None,
            "{id?, path | data: base64 + name} → {id, track, cues, warnings}",
            has_doc,
            captions_attach
        ),
        cmd!("media.captions.remove", "Remove Caption Track", [], None, "{id?, track: media id}", has_doc, captions_remove),
        cmd!("media.captions.select", "Use Caption Track", [], None, "{id?, track: media id}", has_doc, captions_select),
        cmd!(query "media.captions.list", "List Caption Tracks", [], None, "{id?} → {id, tracks: [{id, name, available}], selected}", has_doc, captions_list),
        cmd!(query "media.captions.at", "Caption Text at Media Time", [], None, "{id?, ms} → {id, text: [string]}", has_doc, captions_at),
        cmd!(noundo "media.gifPlay", "Play/Pause GIF", [], None, "{id?, play?: bool (default: toggle)} → {id, playing}", has_doc, gif_play),
    ]
}

/// The media shape a command acts on: `id` / `ids` / the selection, else the only media shape on
/// the current slide.
fn target(s: &Session, p: &Value, cmd: &str) -> Result<(ShapeId, MediaClip)> {
    let st = s.doc()?;
    let media_of = |id: ShapeId| st.shape(id).and_then(|sh| if let ShapeKind::Media(m) = &sh.kind { Some((id, m.clone())) } else { None });
    let ids = targets(s, p)?;
    if let Some(found) = ids.iter().find_map(|id| media_of(*id)) {
        return Ok(found);
    }
    if !ids.is_empty() && (p.get("id").is_some() || p.get("ids").is_some()) {
        return Err(bad(cmd, "not a media shape"));
    }
    let all: Vec<(ShapeId, MediaClip)> = st.shapes().iter().filter_map(|sh| media_of(sh.id)).collect();
    match all.len() {
        1 => Ok(all.into_iter().next().ok_or_else(|| bad(cmd, "no media"))?),
        0 => Err(bad(cmd, "no audio or video on this slide")),
        _ => Err(bad(cmd, "select an audio or video, or pass `id`")),
    }
}

fn request(s: &mut Session, p: &Value, cmd: &str, action: &str, ms: Option<u64>) -> Result<Value> {
    let (shape, _) = target(s, p, cmd)?;
    let selection = s.doc()?.selection.clone();
    s.ui_requests.push(UiRequest::Media { action: action.into(), shape, ms, selection });
    Ok(json!({"id": shape}))
}

fn ms_param(p: &Value, key: &str) -> Option<u64> {
    p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0).map(|v| v as u64)
}

fn play(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.play", "play", ms_param(p, "from"))
}
fn pause(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.pause", "pause", None)
}
fn toggle(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.toggle", "toggle", None)
}
fn stop(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.stop", "stop", None)
}
fn seek(s: &mut Session, p: &Value) -> Result<Value> {
    let ms = ms_param(p, "ms").ok_or_else(|| bad("media.seek", "missing `ms`"))?;
    request(s, p, "media.seek", "seek", Some(ms))
}

pub(crate) fn probe_json(info: &deckcraft_media::MediaInfo) -> Value {
    json!({
        "container": info.container,
        "durationMs": info.duration_ms,
        "playable": info.playable(),
        "audio": info.audio.as_ref().map(|a| json!({"codec": a.codec, "sampleRate": a.sample_rate, "channels": a.channels, "decodable": a.decodable})),
        "video": info.video.as_ref().map(|v| json!({"codec": v.codec, "width": v.width, "height": v.height, "fps": (v.fps * 1000.0).round() / 1000.0, "frames": v.frames, "decodable": v.decodable})),
    })
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let (id, m) = target(s, p, "media.info")?;
    let st = s.doc()?;
    let item = st.doc.media(m.media).ok_or_else(|| EngineError::Other("the media data is missing".into()))?;
    let probe = deckcraft_media::probe(&item.data).map(|i| probe_json(&i)).unwrap_or_else(|e| json!({"error": e.to_string()}));
    Ok(json!({
        "id": id,
        "name": item.name,
        "contentType": item.content_type,
        "bytes": item.data.len(),
        "video": m.video,
        "durationMs": m.duration_ms,
        "width": m.width,
        "height": m.height,
        "poster": m.poster.is_some(),
        "probe": probe,
        "options": {
            "autoplay": m.autoplay, "loop": m.loop_play, "rewind": m.rewind, "acrossSlides": m.play_across_slides,
            "hide": m.hide_while_not_playing, "fullScreen": m.full_screen, "volume": m.volume,
            "trimStart": m.trim_start_ms, "trimEnd": m.trim_end_ms, "fadeIn": m.fade_in_ms, "fadeOut": m.fade_out_ms,
        },
        "status": s.media_status.get(&id),
    }))
}

fn clip_mut<'a>(doc: &'a mut Presentation, sel: &crate::Selection, id: ShapeId, cmd: &str) -> Result<&'a mut MediaClip> {
    match crate::shapes_mut(doc, sel).and_then(|shapes| deckcraft_model::find_shape_mut(shapes, id)).map(|shape| &mut shape.kind) {
        Some(ShapeKind::Media(clip)) => Ok(clip),
        _ => Err(bad(cmd, "not a media shape")),
    }
}

fn captions_attach(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "media.captions.attach";
    let (id, clip) = target(s, p, cmd)?;
    if !s.doc()?.doc.media(clip.media).is_some_and(|item| item.link.is_none() && !item.data.is_empty()) {
        return Err(bad(cmd, "Caption files require embedded audio or video"));
    }
    let (name, bytes) = super::insert::media_bytes(p, cmd)?;
    let parsed = Track::parse(&bytes, &name).map_err(|error| bad(cmd, error))?;
    let name = name.rsplit(['/', '\\']).next().unwrap_or(&name);
    let content_type = if name.to_ascii_lowercase().ends_with(".vtt") { "text/vtt" } else { "application/x-subrip" };
    let track = s.edit(|doc, sel| {
        let track = crate::media_refs::add_media(doc, name, content_type, bytes).ok_or_else(|| bad(cmd, NO_ID_SPACE))?;
        let clip = clip_mut(doc, sel, id, cmd)?;
        if !clip.captions.contains(&track) {
            clip.captions.push(track);
        }
        Ok(track)
    })?;
    let text = if parsed.warnings.is_empty() { "Caption file attached" } else { "Caption file attached. Some cues could not be read." };
    s.ui_requests.push(UiRequest::Message { text: text.into() });
    Ok(json!({"id": id, "track": track, "cues": parsed.cue_count(), "warnings": parsed.warnings}))
}

fn edit_caption_order(s: &mut Session, p: &Value, cmd: &str, select: bool) -> Result<Value> {
    let (id, clip) = target(s, p, cmd)?;
    let track: MediaId = serde_json::from_value(p["track"].clone()).map_err(|_| bad(cmd, "missing or invalid `track`"))?;
    let index = clip.captions.iter().position(|&item| item == track).ok_or_else(|| bad(cmd, "No such caption track"))?;
    if !select || index > 0 {
        s.edit(|doc, sel| {
            let tracks = &mut clip_mut(doc, sel, id, cmd)?.captions;
            if select {
                tracks[..=index].rotate_right(1);
            } else {
                tracks.remove(index);
                if !crate::media_refs::presentation_media(doc).contains(&track) {
                    doc.media.retain(|item| item.id != track);
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({"id": id, "track": track}))
}

fn captions_remove(s: &mut Session, p: &Value) -> Result<Value> {
    edit_caption_order(s, p, "media.captions.remove", false)
}

fn captions_select(s: &mut Session, p: &Value) -> Result<Value> {
    edit_caption_order(s, p, "media.captions.select", true)
}

fn captions_list(s: &mut Session, p: &Value) -> Result<Value> {
    let (id, clip) = target(s, p, "media.captions.list")?;
    let doc = &s.doc()?.doc;
    let tracks: Vec<_> = clip
        .captions
        .iter()
        .map(|&track| {
            let item = doc.media(track);
            json!({"id": track, "name": item.map(|item| item.name.as_str()), "available": item.is_some_and(|item| !item.data.is_empty())})
        })
        .collect();
    Ok(json!({"id": id, "tracks": tracks, "selected": clip.captions.first()}))
}

fn captions_at(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "media.captions.at";
    let (id, clip) = target(s, p, cmd)?;
    let ms = p.get("ms").and_then(Value::as_f64).filter(|ms| *ms >= 0.0).ok_or_else(|| bad(cmd, "missing or invalid `ms`"))?;
    let Some(track) = clip.captions.first() else { return Ok(json!({"id": id, "text": []})) };
    let item = s.doc()?.doc.media(*track).ok_or_else(|| bad(cmd, "The caption file is missing"))?;
    let parsed = Track::parse(&item.data, &item.name).map_err(|error| bad(cmd, error))?;
    Ok(json!({"id": id, "text": parsed.at(ms / 1000.0).collect::<Vec<_>>() }))
}

/// A poster frame PNG for video bytes at `ms`.
pub(crate) fn poster_png(bytes: &deckcraft_media::Bytes, ms: u64) -> Option<Vec<u8>> {
    match deckcraft_media::poster_png(bytes, ms as f64 / 1000.0) {
        Ok(png) => Some(png),
        Err(e) => {
            log::info!("no poster frame: {e}");
            None
        }
    }
}

fn poster_frame(s: &mut Session, p: &Value) -> Result<Value> {
    let (id, m) = target(s, p, "media.posterFrame")?;
    if !m.video {
        return Err(bad("media.posterFrame", "only videos have poster frames"));
    }
    let ms = ms_param(p, "ms").or_else(|| s.media_status.get(&id).map(|st: &MediaStatus| st.position_ms)).unwrap_or(0);
    let data = s.doc()?.doc.media(m.media).map(|i| i.data.clone()).ok_or_else(|| EngineError::Other("the media data is missing".into()))?;
    let png = poster_png(&data, ms).ok_or_else(|| EngineError::Other("no frame could be decoded there".into()))?;
    let name = format!("poster{id}.png");
    let poster = s.edit(|doc, _| doc.add_media(&name, "image/png", png).ok_or_else(|| bad("media.posterFrame", NO_ID_SPACE)))?;
    edit_shapes(s, &json!({"id": id}), "media.posterFrame", |sh| {
        if let ShapeKind::Media(m) = &mut sh.kind {
            m.poster = Some(poster);
        }
        Ok(())
    })?;
    Ok(json!({"id": id, "ms": ms}))
}

/// Pause or play an animated GIF picture (`id` / `ids` / the selection, else the only one on the
/// slide). The UI host keeps its clock: a paused GIF holds its frame and resumes from it.
fn gif_play(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "media.gifPlay";
    let st = s.doc()?;
    let is_gif = |id: ShapeId| {
        let Some(ShapeKind::Picture { fill }) = st.shape(id).map(|sh| &sh.kind) else { return false };
        st.doc.media(fill.media).and_then(|m| crate::render::gif_frame(&m.data, &fill.adjust, 0.0)).is_some()
    };
    let ids = targets(s, p)?;
    let id = match ids.iter().copied().find(|id| is_gif(*id)) {
        Some(id) => id,
        None if !ids.is_empty() && (p.get("id").is_some() || p.get("ids").is_some()) => return Err(bad(cmd, "not an animated GIF")),
        None => match st.shapes().iter().map(|sh| sh.id).filter(|id| is_gif(*id)).collect::<Vec<_>>().as_slice() {
            [id] => *id,
            [] => return Err(bad(cmd, "no animated GIF on this slide")),
            _ => return Err(bad(cmd, "select an animated GIF, or pass `id`")),
        },
    };
    let play = bool_param(p, "play").unwrap_or_else(|| s.gif_paused.contains(&id));
    if play {
        s.gif_paused.remove(&id);
    } else {
        s.gif_paused.insert(id);
    }
    Ok(json!({"id": id, "playing": play}))
}

#[cfg(test)]
mod tests {
    use deckcraft_model::ShapeId;
    use serde_json::json;

    use crate::cmd::{base64_decode, base64_encode};
    use crate::{MediaStatus, Session, UiRequest};

    fn wav() -> Vec<u8> {
        let rate = 8000u32;
        let samples: Vec<i16> = (0..rate / 2).map(|i| ((i as f32 * 0.3).sin() * 3000.0) as i16).collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        for v in [
            16u32.to_le_bytes().to_vec(),
            1u16.to_le_bytes().to_vec(),
            1u16.to_le_bytes().to_vec(),
            rate.to_le_bytes().to_vec(),
            (rate * 2).to_le_bytes().to_vec(),
            2u16.to_le_bytes().to_vec(),
            16u16.to_le_bytes().to_vec(),
        ] {
            b.extend_from_slice(&v);
        }
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    #[test]
    fn insert_audio_probes_and_play_requests_reach_the_host() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let r = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav())})).expect("insert");
        assert_eq!(r["durationMs"], 500);
        assert_eq!(r["playable"], true);
        let id = r["id"].as_u64().expect("id");
        s.ui_requests.clear();
        s.execute("media.play", &json!({"from": 100})).expect("play");
        let selection = s.doc().expect("doc").selection.clone();
        assert_eq!(s.ui_requests, vec![UiRequest::Media { action: "play".into(), shape: ShapeId(id as u32), ms: Some(100), selection }]);
        s.execute("media.seek", &json!({"id": id, "ms": 250})).expect("seek");
        assert!(s.execute("media.seek", &json!({"id": id})).is_err());
        // The host reports state; media.info returns it with the probe.
        s.media_status.insert(ShapeId(id as u32), MediaStatus { state: "playing".into(), position_ms: 250, duration_ms: 500, error: None });
        let i = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(i["probe"]["audio"]["sampleRate"], 8000);
        assert_eq!(i["probe"]["container"], "wav");
        assert_eq!(i["status"]["positionMs"], 250);
        assert_eq!(i["status"]["state"], "playing");
        assert!(s.execute("media.posterFrame", &json!({})).is_err(), "audio has no poster frame");
    }

    #[test]
    fn a_video_reopened_from_pptx_keeps_its_length_and_size() {
        let mut s = Session::with_new();
        let clip = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
        s.execute("insert.video", &json!({"name": "clip.mp4", "data": base64_encode(clip)})).expect("insert");
        let before = s.execute("media.info", &json!({})).expect("info");
        assert!(before["durationMs"].as_u64().is_some_and(|ms| ms > 0));
        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let after = s.execute("media.info", &json!({})).expect("info");
        for key in ["durationMs", "width", "height"] {
            assert_eq!(after[key], before[key], "{key}");
        }
    }

    #[test]
    fn offline_captions_survive_native_save_and_a_cross_deck_paste() {
        // Original synthetic timed text. The WAV is generated above and the video is the existing synthetic codec fixture.
        let srt = b"1\n00:00:00,100 --> 00:00:00,300\nAudio cue\n";
        let vtt = b"WEBVTT\n\n00:00:00.000 --> 00:00:00.400\n<i>Video cue</i>\n";
        let mut s = Session::with_new();
        for (cmd, name, media, track_name, captions, text) in [
            ("insert.audio", "tone.wav", wav(), "audio.srt", srt.as_slice(), "Audio cue"),
            (
                "insert.video",
                "clip.mp4",
                include_bytes!("../../../media/tests/fixtures/clip-h264.mp4").to_vec(),
                "video.vtt",
                vtt.as_slice(),
                "Video cue",
            ),
        ] {
            let id = s.execute(cmd, &json!({"name": name, "data": base64_encode(&media)})).unwrap()["id"].clone();
            assert!(s.execute("media.captions.attach", &json!({"id": id, "name": track_name, "data": base64_encode(b"invalid")})).is_err());
            assert_eq!(s.execute("media.captions.list", &json!({"id": id})).unwrap()["tracks"], json!([]));
            let track =
                s.execute("media.captions.attach", &json!({"id": id, "name": track_name, "data": base64_encode(captions)})).unwrap()["track"].clone();
            let save = s.execute("file.saveBytes", &json!({"format": "deckcraft"})).unwrap();
            s.execute("file.openBytes", &json!({"name": "saved.deckcraft", "data": save["data"]})).unwrap();
            assert_eq!(s.execute("media.captions.list", &json!({"id": id})).unwrap()["selected"], track);
            let stored = s.doc().unwrap().doc.media(serde_json::from_value(track).unwrap()).unwrap();
            assert_eq!(stored.data.as_slice(), captions);
            s.execute("edit.select", &json!({"ids": [id]})).unwrap();
            s.execute("edit.copy", &json!({})).unwrap();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(s.execute("media.captions.at", &json!({"ms": 200})).unwrap()["text"], json!([text]));
            assert_eq!(s.execute("media.captions.at", &json!({"ms": 450})).unwrap()["text"], json!([]));
            let list = s.execute("media.captions.list", &json!({})).unwrap();
            s.execute("media.captions.remove", &json!({"track": list["selected"]})).unwrap();
            assert_eq!(s.execute("media.captions.list", &json!({})).unwrap()["tracks"], json!([]));
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.execute("media.captions.at", &json!({"ms": 200})).unwrap()["text"], json!([text]));
        }
    }

    #[test]
    fn offline_caption_attachment_preserves_format_when_bytes_match_other_media() {
        // Original synthetic SRT and generated WAV.
        let captions = base64_encode(b"1\n00:00:00,000 --> 00:00:01,000\nA cue\n");
        let mut s = Session::with_new();
        let id = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav())})).unwrap()["id"].clone();
        let other = s.execute("insert.audio", &json!({"name": "unplayable.wav", "data": captions})).unwrap()["id"].clone();
        let track = s.execute("media.captions.attach", &json!({"id": id, "name": "cue.srt", "data": captions})).unwrap()["track"].clone();
        assert_eq!(s.execute("media.captions.at", &json!({"id": id, "ms": 0})).unwrap()["text"], json!(["A cue"]));
        assert_eq!(s.execute("media.info", &json!({"id": other})).unwrap()["name"], "unplayable.wav");
        assert_eq!(s.execute("media.captions.attach", &json!({"id": id, "name": "same.SRT", "data": captions})).unwrap()["track"], track);
    }

    fn check_caption_paste_collision(same_id: bool) {
        // Original synthetic SRT and generated WAV.
        let captions = base64_encode(b"1\n00:00:00,000 --> 00:00:01,000\nA pasted cue\n");
        let audio = json!({"name": "tone.wav", "data": base64_encode(&wav())});
        let mut s = Session::with_new();
        let id = s.execute("insert.audio", &audio).unwrap()["id"].clone();
        let track = s.execute("media.captions.attach", &json!({"id": id, "name": "cue.srt", "data": captions})).unwrap()["track"].clone();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("insert.audio", &audio).unwrap();
        if !same_id {
            s.execute("insert.audio", &json!({"name": "different.wav", "data": base64_encode(b"other bytes")})).unwrap();
        }
        let other = s.execute("insert.audio", &json!({"name": "unplayable.wav", "data": captions})).unwrap()["id"].clone();
        let (_, clip) = super::target(&s, &json!({"id": other}), "media.info").unwrap();
        assert_eq!(json!(clip.media) == track, same_id);
        s.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(s.execute("media.captions.at", &json!({"ms": 0})).unwrap()["text"], json!(["A pasted cue"]));
        assert_eq!(s.execute("media.info", &json!({"id": other})).unwrap()["name"], "unplayable.wav");
    }

    #[test]
    fn offline_caption_paste_rejects_an_incompatible_same_id() {
        check_caption_paste_collision(true);
    }

    #[test]
    fn offline_caption_paste_rejects_an_incompatible_byte_match() {
        check_caption_paste_collision(false);
    }

    #[test]
    fn offline_caption_reuse_slides_preserves_the_caption_format() {
        // Original synthetic WebVTT and generated WAV.
        let captions = base64_encode(b"WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nA reused cue\n");
        let mut s = Session::with_new();
        s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav())})).unwrap();
        s.execute("media.captions.attach", &json!({"name": "cue.vtt", "data": captions})).unwrap();
        let saved = s.execute("file.saveBytes", &json!({"format": "deckcraft"})).unwrap();
        s.execute("file.new", &json!({})).unwrap();
        let other = s.execute("insert.audio", &json!({"name": "unplayable.wav", "data": captions})).unwrap()["id"].clone();
        s.execute("slide.reuse", &json!({"name": "source.deckcraft", "data": saved["data"], "slides": [0]})).unwrap();
        s.execute("slide.go", &json!({"index": 1})).unwrap();
        assert_eq!(s.execute("media.captions.at", &json!({"ms": 0})).unwrap()["text"], json!(["A reused cue"]));
        s.execute("slide.go", &json!({"index": 0})).unwrap();
        assert_eq!(s.execute("media.info", &json!({"id": other})).unwrap()["name"], "unplayable.wav");
    }

    #[test]
    fn choosing_and_removing_caption_tracks_keeps_shared_media() {
        let mut s = Session::with_new();
        let id = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav())})).unwrap()["id"].clone();
        let mut tracks = Vec::new();
        for text in ["First", "Second"] {
            // Original cue text for the two alternatives.
            let vtt = format!("WEBVTT\n\n00:00.000 --> 00:00.400\n{text}\n");
            tracks.push(
                s.execute("media.captions.attach", &json!({"id": id, "name": format!("{text}.vtt"), "data": base64_encode(vtt.as_bytes())})).unwrap()
                    ["track"]
                    .clone(),
            );
        }
        assert_eq!(s.execute("media.captions.at", &json!({"id": id, "ms": 100})).unwrap()["text"], json!(["First"]));
        s.execute("media.captions.select", &json!({"id": id, "track": tracks[1]})).unwrap();
        assert_eq!(s.execute("media.captions.at", &json!({"id": id, "ms": 100})).unwrap()["text"], json!(["Second"]));
        s.execute("edit.duplicate", &json!({"ids": [id]})).unwrap();
        let other = s.doc().unwrap().selection.shapes[0];
        s.execute("media.captions.remove", &json!({"id": id, "track": tracks[1]})).unwrap();
        assert_eq!(s.execute("media.captions.at", &json!({"id": id, "ms": 100})).unwrap()["text"], json!(["First"]));
        assert_eq!(s.execute("media.captions.at", &json!({"id": other, "ms": 100})).unwrap()["text"], json!(["Second"]));
        s.execute("media.captions.remove", &json!({"id": other, "track": tracks[1]})).unwrap();
        assert!(!s.doc().unwrap().doc.media.iter().any(|item| item.name == "Second.vtt"));
    }

    #[test]
    fn media_commands_need_media() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        assert!(s.execute("media.play", &json!({})).is_err());
        let sh = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 10, 10]})).expect("shape");
        assert!(s.execute("media.play", &json!({"id": sh["id"]})).is_err());
    }

    #[test]
    fn gif_play_pauses_and_resumes_an_animated_gif() {
        use image::{Delay, Frame, Rgba, RgbaImage};
        let frame = |c: [u8; 4]| Frame::from_parts(RgbaImage::from_pixel(8, 8, Rgba(c)), 0, 0, Delay::from_numer_denom_ms(100, 1));
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif).encode_frames([frame([255, 0, 0, 255]), frame([0, 0, 255, 255])]).expect("gif");
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        assert!(s.execute("media.gifPlay", &json!({})).is_err(), "no GIF yet");
        let r = s.execute("insert.picture", &json!({"name": "a.gif", "data": base64_encode(&gif)})).expect("insert");
        let id = ShapeId(r["id"].as_u64().expect("id") as u32);
        let r = s.execute("media.gifPlay", &json!({})).expect("toggle");
        assert_eq!(r["playing"], false);
        assert!(s.gif_paused.contains(&id));
        let r = s.execute("media.gifPlay", &json!({"id": id, "play": true})).expect("play");
        assert_eq!(r["playing"], true);
        assert!(s.gif_paused.is_empty());
        let sh = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 10, 10]})).expect("shape");
        assert!(s.execute("media.gifPlay", &json!({"id": sh["id"]})).is_err());
    }

    #[test]
    fn wma_inserts_but_reports_unplayable() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        // A minimal ASF header object with no children.
        let mut asf = vec![];
        asf.extend_from_slice(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
        asf.extend_from_slice(&30u64.to_le_bytes());
        asf.extend_from_slice(&[0; 6]);
        let r = s.execute("insert.audio", &json!({"name": "song.wma", "data": base64_encode(&asf)})).expect("insert");
        assert_eq!(r["playable"], false);
        assert!(r["warning"].as_str().is_some_and(|w| w.contains("can't be played")), "{r}");
    }

    #[test]
    fn audio_only_asf_saves_as_sound() {
        let mut s = Session::with_new();
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.wma");
        let r = s.execute("insert.audio", &json!({"name": "tone.asf", "data": base64_encode(bytes)})).expect("insert");
        assert_eq!(r["contentType"], "audio/x-ms-wma", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        let zip = base64_decode(saved["data"].as_str().unwrap()).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.iter().any(|n| n == "ppt/media/media1.wma"), "{names:?}");
        assert!(!names.iter().any(|n| n.ends_with(".wmv")), "{names:?}");

        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let info = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(info["video"], false, "{info}");
        assert!(info["durationMs"].as_u64().is_some_and(|ms| ms > 0), "{info}");
        assert_eq!(info["contentType"], "audio/x-ms-wma", "{info}");
    }

    #[test]
    fn a_video_container_inserted_as_video_stays_a_movie() {
        let mut s = Session::with_new();
        let clip = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
        let r = s.execute("insert.video", &json!({"name": "clip.mp4", "data": base64_encode(clip)})).expect("insert");
        assert_eq!(r["contentType"], "video/mp4", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let info = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(info["video"], true, "{info}");
        assert_eq!(info["contentType"], "video/mp4", "{info}");
    }

    #[test]
    fn insert_video_still_rejects_an_audio_only_file() {
        let mut s = Session::with_new();
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.wma");
        let err = s.execute("insert.video", &json!({"name": "tone.asf", "data": base64_encode(bytes)})).unwrap_err();
        assert!(err.to_string().contains("has no video"), "{err}");
    }

    #[test]
    fn unreadable_audio_is_still_refused() {
        let mut s = Session::with_new();
        let err = s.execute("insert.audio", &json!({"name": "tone.wma", "data": base64_encode(b"not media")})).unwrap_err();
        assert!(err.to_string().contains("is not a supported audio file"), "{err}");
    }

    #[test]
    fn audio_only_ogv_saves_as_sound() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.ogg");
        let r = s.execute("insert.audio", &json!({"name": "tone.ogv", "data": base64_encode(bytes)})).expect("insert");
        assert_eq!(r["contentType"], "audio/ogg", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        let zip = base64_decode(saved["data"].as_str().unwrap()).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.iter().any(|n| n == "ppt/media/media1.ogg"), "{names:?}");
        assert!(!names.iter().any(|n| n.ends_with(".ogv")), "{names:?}");
    }

    #[test]
    fn a_vp8_webm_is_playable_and_warns_that_only_the_audio_plays() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let clip = include_bytes!("../../../media/tests/fixtures/clip-vp8.webm");
        let r = s.execute("insert.video", &json!({"name": "clip.webm", "data": base64_encode(clip)})).expect("insert");
        assert_eq!(r["playable"], true, "the Vorbis track plays: {r}");
        let w = r["warning"].as_str().expect("the VP8 track can't be shown");
        assert!(w.contains("VP8") && w.contains("only the audio plays"), "{w}");
        assert!(matches!(s.ui_requests.last(), Some(UiRequest::Message { .. })), "the warning reaches the status bar");
    }
}
