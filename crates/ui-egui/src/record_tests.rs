//! Record ▸ Audio: synthetic PCM → WAV, take validation, the microphone error path and the
//! insert/undo round trip through `insert.audio`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::f64::consts::TAU;

use deckcraft_engine::Session;
use deckcraft_media::MicIn;
use deckcraft_model::ShapeKind;
use serde_json::json;

use crate::Services;

use crate::record::{MAX_SECONDS, MAX_WAV_BYTES, MIN_SECONDS, Recorder, check, elapsed_text, encode, max_samples};

/// A microphone whose capture is supplied up front, so tests never touch a device.
struct FakeMic {
    rate: u32,
    samples: Vec<f32>,
    started: bool,
    fail: Option<String>,
}

impl FakeMic {
    fn ok(rate: u32, samples: Vec<f32>) -> Self {
        FakeMic { rate, samples, started: false, fail: None }
    }
    fn failing(message: &str) -> Self {
        FakeMic { rate: 0, samples: Vec::new(), started: false, fail: Some(message.into()) }
    }
}

impl MicIn for FakeMic {
    fn start(&mut self) -> Result<(), String> {
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        self.started = true;
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        if !self.started {
            return (0, Vec::new());
        }
        (self.rate, std::mem::take(&mut self.samples))
    }
    fn captured(&self) -> usize {
        self.samples.len()
    }
    fn stop(&mut self) {
        self.started = false;
    }
}

fn tone(rate: u32, secs: f64) -> Vec<f32> {
    let n = (rate as f64 * secs) as usize;
    (0..n).map(|i| (TAU * 440.0 * i as f64 / rate as f64).sin() as f32 * 0.5).collect()
}

#[test]
fn synthetic_pcm_becomes_a_mono_16_bit_wav() {
    let rate = 48_000;
    let samples = tone(rate, 0.5);
    let wav = encode(rate, &samples).expect("encode");
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1, "PCM");
    assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1, "mono");
    assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), rate);
    assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16, "16-bit");
    assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize, samples.len() * 2);
    let info = deckcraft_media::probe(&std::sync::Arc::new(wav)).expect("probe");
    assert_eq!(info.container, "wav");
    assert!((info.duration() - 0.5).abs() < 1e-3, "duration {}", info.duration());
    assert!(info.playable());
    let audio = info.audio.expect("audio");
    assert_eq!((audio.channels, audio.sample_rate), (1, rate));
}

#[test]
fn a_take_shorter_than_the_minimum_is_refused() {
    let too_short = vec![0.0; (8_000.0 * (MIN_SECONDS - 0.05)) as usize];
    assert!(encode(8_000, &too_short).is_err());
    // Exactly the minimum is accepted.
    let shortest = vec![0.0; (8_000.0 * MIN_SECONDS) as usize];
    let wav = encode(8_000, &shortest).expect("minimum take");
    assert_eq!(deckcraft_media::probe(&std::sync::Arc::new(wav)).expect("probe").audio.expect("audio").channels, 1);
    assert!(check(8_000, 0).is_err(), "an empty take is refused");
    assert!(check(0, 8_000).is_err(), "a take with no rate is refused");
}

#[test]
fn a_take_is_capped_by_duration_and_size() {
    // At 8 kHz the ten-minute limit is smaller than the byte budget.
    assert_eq!(max_samples(8_000), (8_000.0 * MAX_SECONDS) as usize);
    assert!(check(8_000, max_samples(8_000) + 1).is_err());
    // 16-bit mono at 192 kHz is 384 kB/s, so the 64 MiB byte budget bites before ten minutes.
    assert_eq!(max_samples(192_000), (MAX_WAV_BYTES - 44) / 2);
    assert!(max_samples(192_000) < 192_000 * MAX_SECONDS as usize, "the byte budget is smaller than ten minutes at this rate");
    assert!(check(192_000, (MAX_WAV_BYTES - 44) / 2 + 1).is_err());
    assert!(check(192_000, max_samples(192_000)).is_ok());
    assert_eq!(elapsed_text(0.0), "0:00.0");
    assert_eq!(elapsed_text(65.34), "1:05.3");
    assert_eq!(elapsed_text(f64::NAN), "0:00.0");
}

#[test]
fn a_device_or_permission_error_leaves_the_recorder_idle() {
    let mut rec = Recorder::default();
    let mut mic = FakeMic::failing("permission denied");
    let e = rec.start(Some(&mut mic), 0.0, crate::FileTarget::Absent).expect_err("start must fail");
    assert!(e.contains("permission denied"), "{e}");
    assert!(!rec.is_recording());
    assert!(rec.start(None, 0.0, crate::FileTarget::Absent).is_err(), "no microphone is reported, not a panic");
    let mut mic = FakeMic::ok(8_000, tone(8_000, 0.5));
    rec.start(Some(&mut mic), 0.0, crate::FileTarget::Absent).expect("start");
    assert!(rec.start(Some(&mut mic), 0.0, crate::FileTarget::Absent).is_err(), "a second take is refused");
    rec.cancel(Some(&mut mic));
    assert!(!rec.is_recording());
}

#[test]
fn start_needs_a_presentation_and_a_microphone() {
    let mut app = crate::test_harness::test_app(Session::new(), Services::default());
    assert!(app.start_audio_recording().is_err(), "no presentation");
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mut app = crate::test_harness::test_app(s, Services::default());
    let e = app.start_audio_recording().expect_err("no microphone");
    assert!(e.contains("isn't available"), "{e}");
    assert!(!app.audio_recording());
}

#[test]
fn record_actions_are_registered_and_recording_starts_capture() {
    let mut app = crate::test_harness::test_app(Session::with_new(), Services::default());
    let states = crate::app::catalog::command_states(&mut app);
    let state = states.get(&craft::keymap::CommandRef::new("audio.record")).expect("audio.record is catalogued");
    assert!(!state.is_enabled(), "Record Audio is disabled with no microphone");
    assert!(app.run("audio.record", json!({})).is_err());

    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let services = Services { mic: Some(Box::new(FakeMic::ok(8_000, tone(8_000, 0.5)))), ..Default::default() };
    let mut app = crate::test_harness::test_app(s, services);
    let states = crate::app::catalog::command_states(&mut app);
    let state = states.get(&craft::keymap::CommandRef::new("audio.record")).expect("audio.record is catalogued");
    assert!(state.is_enabled(), "Record Audio is enabled with a microphone");
    app.run("audio.record", json!({})).expect("Record Audio starts the take");
    assert!(app.audio_recording());
    app.cancel_audio_recording();

    app.run("show.record", json!({"from": 0})).expect("Record Slide Show");
    let show = app.show.as_ref().expect("the show started");
    assert!(show.record, "show.record starts the Record view");
    assert!(show.record_view.captured, "the take is initialized as captured");
}

#[test]
fn recording_inserts_one_undoable_audio_shape() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let before = s.doc().expect("doc").doc.slides.iter().map(|sl| sl.shapes.len()).sum::<usize>();
    // Silence: a valid take, and it must not be mistaken for "no device".
    let mic = FakeMic::ok(8_000, vec![0.0; (8_000.0 * 0.5) as usize]);
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.start_audio_recording().expect("start");
    app.tick_audio_recording();
    app.stop_audio_recording().expect("stop");

    let d = app.session.active().expect("doc");
    let media: Vec<_> = d.doc.slides.iter().flat_map(|sl| sl.shapes.iter()).filter(|sh| matches!(sh.kind, ShapeKind::Media(_))).collect();
    assert_eq!(media.len(), 1, "one audio shape");
    assert!(matches!(media[0].kind, ShapeKind::Media(_)), "not media");
    let ShapeKind::Media(clip) = &media[0].kind else { return };
    assert!(!clip.video);
    assert!(clip.duration_ms >= 400, "duration {}", clip.duration_ms);
    let item = d.doc.media(clip.media).expect("media item");
    assert_eq!(item.name, "Recording 1.wav");
    assert!(item.data.starts_with(b"RIFF"));
    let info = deckcraft_media::probe(&item.data).expect("probe");
    assert!(info.playable() && info.audio.is_some());
    assert_eq!(d.selection.shapes, vec![media[0].id], "the new clip is selected");

    app.session.execute("edit.undo", &json!({})).expect("undo");
    let after = app.session.active().expect("doc").doc.slides.iter().map(|sl| sl.shapes.len()).sum::<usize>();
    assert_eq!(after, before, "one undo removes the recording");
}

/// A microphone that opens and then loses its device, as an unplugged one does: `start` succeeds
/// and `failure()` reports why capture stopped.
struct LostMic {
    lost: bool,
}

impl MicIn for LostMic {
    fn start(&mut self) -> Result<(), String> {
        self.lost = true;
        Ok(())
    }
    fn take(&mut self) -> (u32, Vec<f32>) {
        (8_000, tone(8_000, 0.5))
    }
    fn failure(&self) -> Option<String> {
        self.lost.then(|| "the device was unplugged".into())
    }
    fn stop(&mut self) {
        // Native `CpalIn::stop` drops the state, so a later `failure()` is None.
        self.lost = false;
    }
}

#[test]
fn a_microphone_lost_mid_take_keeps_the_samples_and_says_why() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(LostMic { lost: true })), ..Default::default() });
    app.start_audio_recording().expect("start");
    assert!(app.record.is_recording(), "the take runs");
    app.tick_audio_recording();
    assert!(!app.record.is_recording(), "the take is finished, not left counting");
    let status = app.status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("The microphone stopped") && status.contains("unplugged"), "{status}");
    assert!(status.contains("kept"), "the samples collected before the failure are kept: {status}");
    let toast = app.toast.as_ref().expect("a notice the user must see");
    assert!(toast.sticky, "the notice stays until it is closed");
    assert!(toast.text.contains("unplugged"), "{}", toast.text);
    let d = app.session.active().expect("doc");
    let clips: Vec<_> = d
        .doc
        .slides
        .iter()
        .flat_map(|sl| sl.shapes.iter())
        .filter_map(|sh| match &sh.kind {
            ShapeKind::Media(clip) => Some(clip),
            _ => None,
        })
        .collect();
    assert_eq!(clips.len(), 1, "the recovered samples become one clip");
    let item = d.doc.media(clips[0].media).expect("media item");
    let info = deckcraft_media::probe(&item.data).expect("probe");
    assert!(info.playable() && info.audio.is_some(), "the recovered clip is playable audio");
    assert!(info.duration() >= 0.4, "the captured duration survives: {}", info.duration());
}

#[test]
fn stop_detects_a_microphone_failure_before_the_next_tick_and_warns() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(LostMic { lost: true })), ..Default::default() });
    app.start_audio_recording().expect("start");
    assert!(app.record.is_recording());
    app.stop_audio_recording().expect("Stop recovers the buffered samples");
    let status = app.status.as_ref().map(|(m, _)| m.clone()).unwrap_or_default();
    assert!(status.contains("microphone stopped") && status.contains("unplugged"), "{status}");
    let toast = app.toast.as_ref().expect("sticky warning");
    assert!(toast.sticky && toast.text.contains("unplugged"), "{}", toast.text);
    let d = app.session.active().expect("doc");
    let clip = d
        .doc
        .slides
        .iter()
        .flat_map(|sl| sl.shapes.iter())
        .find_map(|sh| match &sh.kind {
            ShapeKind::Media(clip) => Some(clip),
            _ => None,
        })
        .expect("recovered audio inserted");
    let item = d.doc.media(clip.media).expect("media");
    let info = deckcraft_media::probe(&item.data).expect("probe");
    assert!(info.playable() && info.duration() >= 0.4);
}

#[test]
fn a_recording_name_checks_the_destination_presentation() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let wav = encode(8_000, &vec![0.0f32; 4_000]).expect("wav");
    s.execute("insert.audio", &json!({"name": "Recording 1.wav", "data": deckcraft_engine::cmd::base64_encode(&wav)})).expect("existing audio");
    let a_uid = s.active().expect("doc").uid;
    let mic = FakeMic::ok(8_000, vec![0.0; 4_000]);
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.start_audio_recording().expect("start on A");
    app.tick_audio_recording();
    app.session.execute("file.new", &json!({})).expect("switch to B");
    assert_ne!(app.session.active().unwrap().uid, a_uid);
    app.stop_audio_recording().expect("stop inserts into A");
    let a = app.session.documents().iter().find(|d| d.uid == a_uid).expect("A stays open");
    let names: Vec<&str> = a.doc.media.iter().map(|m| m.name.as_str()).collect();
    assert!(names.contains(&"Recording 2.wav"), "the destination already owns Recording 1.wav: {names:?}");
}

#[test]
fn a_sticky_microphone_notice_is_not_replaced_by_a_transient_one() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(LostMic { lost: true })), ..Default::default() });
    app.start_audio_recording().expect("start");
    app.tick_audio_recording();
    let before = app.toast.as_ref().map(|t| t.text.clone()).expect("the failure notice");
    app.notify("Saved");
    assert_eq!(app.toast.as_ref().map(|t| t.text.clone()), Some(before), "the failure stays until closed");
    assert_eq!(app.toast_queue, vec!["Saved".to_string()], "the later notice waits instead of being lost");
    // Closing the failure shows the notice that waited.
    app.toast = None;
    crate::toast::show_queued(&mut app);
    assert_eq!(app.toast.as_ref().map(|t| t.text.clone()), Some("Saved".to_string()));
}

/// The take outlives the presentation it started in: stopping it retains the WAV instead of
/// silently inserting it into whichever presentation is active, and an explicit choice inserts it.
#[test]
fn a_take_survives_the_presentation_it_started_in_closing() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    s.execute("file.new", &json!({})).expect("a second presentation");
    let mic = FakeMic::ok(8_000, vec![0.0; 4_000]);
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.start_audio_recording().expect("start");
    app.tick_audio_recording();
    app.session.execute("file.close", &json!({})).expect("close the presentation the take was made for");
    let err = app.stop_audio_recording().expect_err("the destination is gone");
    assert!(err.contains("gone"), "{err}");
    assert!(app.record.has_pending(), "the take is retained as pending");
    let d = app.session.active().expect("doc");
    assert!(
        d.doc.slides.iter().flat_map(|sl| sl.shapes.iter()).all(|sh| !matches!(sh.kind, ShapeKind::Media(_))),
        "no silent transfer into the active presentation"
    );
    app.insert_audio_recording_here().expect("an explicit destination inserts it");
    let d = app.session.active().expect("doc");
    assert!(
        d.doc.slides.iter().flat_map(|sl| sl.shapes.iter()).any(|sh| matches!(sh.kind, ShapeKind::Media(_))),
        "the audio lands where the user placed it"
    );
}

/// A direct `file.close` cannot drop a recorder take or a show take.
#[test]
fn a_direct_close_cannot_drop_a_recording_take() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mic = FakeMic::ok(8_000, vec![0.0; 4_000]);
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    app.start_audio_recording().expect("start");
    app.tick_audio_recording();
    let err = app.run("file.close", json!({})).unwrap_err();
    assert!(err.contains("recording"), "{err}");
    assert_eq!(app.session.documents().len(), 1, "the presentation stays open");
    assert!(app.audio_recording(), "the take is still held");
}

/// A folder-confined agent request cannot start the microphone, while the person's app can.
#[test]
fn agent_requests_cannot_start_microphone_capture() {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    let dir = std::env::temp_dir().join(format!("deckcraft-agent-mic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("in")).expect("temp folder");
    let roots = AutomationRoots::new(&[dir.join("in")], &[]).expect("roots").expect("some roots");
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mic = FakeMic::ok(8_000, vec![0.0; 4_000]);
    let mut app = crate::test_harness::test_app(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    let err = file_access::confine(Some(&roots), || app.run("audio.record", json!({}))).unwrap_err();
    assert!(err.contains("agent requests"), "{err}");
    assert!(!app.audio_recording(), "the microphone stayed off");
    assert!(app.run("audio.record", json!({})).is_ok(), "the person can still start it");
    app.cancel_audio_recording();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn record_show_buttons_disable_while_audio_owns_the_microphone() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).expect("slide");
    let mic = FakeMic::ok(8_000, vec![0.0; 4_000]);
    let mut h = crate::test_harness::harness(s, Services { mic: Some(Box::new(mic)), ..Default::default() });
    h.state_mut().ui.tab = "Record".into();
    h.run_steps(2);
    assert!(!h.get_by_label("From Beginning").accesskit_node().is_disabled());
    h.state_mut().run("audio.record", json!({})).expect("Record Audio");
    h.run_steps(2);
    assert!(h.get_by_label("From Beginning").accesskit_node().is_disabled(), "From Beginning is disabled while audio records");
    assert!(h.get_by_label("From Current Slide").accesskit_node().is_disabled(), "From Current Slide is disabled while audio records");
    h.state_mut().cancel_audio_recording();
    h.run_steps(2);
    assert!(!h.get_by_label("From Beginning").accesskit_node().is_disabled(), "the button returns when audio stops");
}
