//! #414: a browser file pick finishes on the document, slide and operation that started it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use craft::host::{PickId, Picked, ScriptedFiles};
use craft::platform::open::DroppedFile;

use deckcraft_model::ShapeKind;
use serde_json::json;

use super::{Services, SlideApp};
use crate::Session;
use crate::app::FileOperation;
use crate::app::files::CameraPick;

fn png() -> Vec<u8> {
    // 1×1 RGB PNG. Enough for `insert.picture` to accept it.
    const HEX: &str =
        "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c63f8cfc0000003010100c9fe92ef0000000049454e44ae426082";
    (0..HEX.len()).step_by(2).map(|i| u8::from_str_radix(&HEX[i..i + 2], 16).expect("hex")).collect()
}

fn wav() -> Vec<u8> {
    let data = [0u8; 8];
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    b
}

fn setup() -> (egui_kittest::Harness<'static, SlideApp>, Arc<ScriptedFiles>) {
    let files = Arc::new(ScriptedFiles::held());
    let installed = files.clone();
    let h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
        platform.host = platform.host.with_files(installed)
    });
    (h, files)
}

fn deliver(files: &ScriptedFiles, ticket: PickId, name: &str, bytes: Vec<u8>) {
    files.answer_to(ticket, Picked::Contents(vec![(name.into(), bytes)]));
}

fn pictures(app: &SlideApp, doc: u64, slide: deckcraft_model::SlideId) -> usize {
    let st = app.session.documents().iter().find(|d| d.uid == doc).expect("document");
    let i = st.doc.slide_index(slide).expect("slide");
    st.doc.slides[i].shapes.iter().filter(|s| matches!(s.kind, ShapeKind::Picture { .. })).count()
}

fn audios(app: &SlideApp, doc: u64, slide: deckcraft_model::SlideId) -> usize {
    let st = app.session.documents().iter().find(|d| d.uid == doc).expect("document");
    let i = st.doc.slide_index(slide).expect("slide");
    st.doc.slides[i].shapes.iter().filter(|s| matches!(s.kind, ShapeKind::Media(ref m) if !m.video)).count()
}

/// Two picks finish in reverse order, after the user has changed slide and document.
/// Each file uses the operation that was requested and lands on the slide that asked.
#[test]
fn late_picker_files_keep_their_document_slide_and_operation() {
    let (mut h, files) = setup();
    let app = h.state_mut();
    let uid_a = app.session.active().unwrap().uid;
    let slide0 = app.session.active().unwrap().current_slide().unwrap().id;
    app.session.execute("slide.new", &json!({})).unwrap();
    let slide1 = app.session.active().unwrap().current_slide().unwrap().id;
    assert_ne!(slide0, slide1);

    // Audio was asked for on slide 1; the picture and the outline on slide 0.
    app.pick_and_insert("audio", "insert.audio");
    app.session.execute("slide.go", &json!({"id": slide0.0})).unwrap();
    app.pick_and_insert("picture", "insert.picture");
    app.pick_and_open();

    app.session.execute("file.new", &json!({})).unwrap();
    let uid_b = app.session.active().unwrap().uid;
    assert_ne!(uid_a, uid_b);
    let shapes_b = app.session.active().unwrap().doc.slides[0].shapes.len();
    // A video was requested on B. Delivering a PNG must not insert a picture anywhere.
    app.pick_and_insert("video", "insert.video");

    let purposes: Vec<String> = files.requests().into_iter().map(|r| r.purpose).collect();
    assert_eq!(purposes, ["audio", "picture", "document", "video"]);
    let audio_id = app.pending_files[0].ticket;
    let picture_id = app.pending_files[1].ticket;
    let outline_id = app.pending_files[2].ticket;
    let video_id = app.pending_files[3].ticket;

    // The video request completes first, while B is still current. A PNG must not become a picture.
    deliver(&files, video_id, "clip.mp4", png());
    app.take_file_answers();
    let status = app.status.as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
    assert!(status.contains("not a supported video") || status.contains("no video"), "{status}");
    assert_eq!(app.session.active().unwrap().doc.slides[0].shapes.len(), shapes_b);

    // The earlier picks then finish in reverse order.
    deliver(&files, outline_id, "talk.md", b"Brought Later\n".to_vec());
    app.take_file_answers();
    deliver(&files, picture_id, "shot.png", png());
    app.take_file_answers();
    deliver(&files, audio_id, "tone.wav", wav());
    app.take_file_answers();

    assert_eq!(app.session.active().unwrap().uid, uid_b, "the view stays on the document the user switched to");
    assert_eq!(app.session.active().unwrap().doc.slides[0].shapes.len(), shapes_b, "the video request must not insert the PNG here");
    assert_eq!(pictures(app, uid_b, app.session.documents().iter().find(|d| d.uid == uid_b).unwrap().doc.slides[0].id), 0);

    let status = app.status.as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
    assert_eq!(pictures(app, uid_a, slide0), 1, "{status}");
    assert_eq!(pictures(app, uid_a, slide1), 0);
    assert_eq!(audios(app, uid_a, slide1), 1);
    assert_eq!(audios(app, uid_a, slide0), 0);
    let a = app.session.documents().iter().find(|d| d.uid == uid_a).unwrap();
    assert!(a.doc.slides.iter().any(|s| s.title() == "Brought Later"), "the outline stays on the document that opened it");
    assert_eq!(a.doc.slides.len(), 3);
    // The user had moved to slide 0 of A before switching documents; B is what's on screen.
    assert_eq!(app.session.active().unwrap().selection.slide, 0);
}

/// The web shell hands files dropped on the canvas to the intake as name and bytes, with no
/// path, once the browser has read them: such a picture lands on the current slide, and a file
/// the browser could not read is reported instead of vanishing.
#[test]
fn a_pathless_drop_with_bytes_inserts_and_an_unread_one_is_reported() {
    let (intake, drops) = craft::platform::open::FileIntake::new(craft::host::Wake::new(|| {}));
    let mut h = crate::test_harness::harness_with(Session::with_new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
        platform.intake = Some(intake)
    });
    h.run_steps(2);
    let (uid, slide) = {
        let doc = h.state().session.active().unwrap();
        (doc.uid, doc.current_slide().unwrap().id)
    };
    let dropped = |name: &str, bytes: Option<Vec<u8>>| DroppedFile { path: None, name: name.into(), bytes: bytes.map(Into::into) };

    drops.dropped(vec![dropped("shot.png", Some(png()))]);
    h.run_steps(2);
    assert_eq!(pictures(h.state(), uid, slide), 1, "the dropped picture is inserted on the slide in view");

    h.state_mut().status = None;
    drops.dropped(vec![dropped("unread.png", None)]);
    h.run_steps(2);
    assert_eq!(pictures(h.state(), uid, slide), 1, "nothing is inserted for an unread file");
    assert!(h.state().status.is_some(), "the unread file is reported");
}

/// Closing the presentation, or dismissing the picker, drops the file instead of inserting
/// it into whatever is open now.
#[test]
fn a_closed_or_cancelled_request_does_not_insert_into_the_active_document() {
    let (mut h, files) = setup();
    let app = h.state_mut();
    let slide = app.session.active().unwrap().current_slide().unwrap().id;
    app.pick_and_insert("picture", "insert.picture");
    app.session.execute("slide.new", &json!({})).unwrap();
    let kept = app.session.active().unwrap().current_slide().unwrap().id;
    app.session.execute("slide.delete", &json!({"ids": [slide.0]})).unwrap();
    app.pick_and_insert("picture", "insert.picture");
    let deleted_slide = app.pending_files[0].ticket;
    let dismiss = app.pending_files[1].ticket;
    files.answer_to(dismiss, Picked::Cancelled);
    app.take_file_answers();
    deliver(&files, dismiss, "late.png", png());
    app.take_file_answers();
    assert_eq!(pictures(app, app.session.active().unwrap().uid, kept), 0, "a file arriving after cancellation is not inserted");

    deliver(&files, deleted_slide, "gone.png", png());
    // An unknown ticket has no operation or captured document to apply.
    deliver(&files, PickId(999), "stray.png", png());
    app.take_file_answers();
    app.take_file_answers();

    assert_eq!(pictures(app, app.session.active().unwrap().uid, kept), 0);
    let status = app.status.as_ref().map(|(t, _)| t.as_str()).unwrap_or("");
    assert!(status.contains("deleted"), "{status}");

    app.session.execute("file.close", &json!({})).unwrap();
    app.session.execute("file.new", &json!({})).unwrap();
    // The deleted-slide request was already consumed. Start another and close before it arrives.
    let closed = app.session.active().unwrap().uid;
    app.pick_and_insert("audio", "insert.audio");
    let audio_id = app.pending_files.last().unwrap().ticket;
    app.session.execute("file.close", &json!({})).unwrap();
    app.session.execute("file.new", &json!({})).unwrap();
    let other = app.session.active().unwrap().uid;
    assert_ne!(closed, other);
    deliver(&files, audio_id, "tone.wav", wav());
    app.take_file_answers();
    let st = app.session.documents().iter().find(|d| d.uid == other).unwrap();
    let n = st.doc.slides.iter().flat_map(|s| s.shapes.iter()).filter(|s| matches!(s.kind, ShapeKind::Media(_))).count();
    assert_eq!(n, 0, "a file for a closed presentation is not inserted into the one now open");
    let status = app.status.as_ref().map(|(t, _)| t.as_str()).unwrap_or("");
    assert!(status.contains("closed"), "{status}");
}

/// A Camera Background replacement chosen on one presentation is applied to that presentation's
/// Cameo even if the user switches to another deck before the picker answers; a fresh deck's first
/// Cameo has the same numeric id, so an untargeted send would change the wrong shape.
#[test]
fn a_camera_replacement_stays_on_the_presentation_that_asked_for_it() {
    let (mut h, files) = setup();
    let app = h.state_mut();
    let uid_a = app.session.active().unwrap().uid;
    let id_a = app.session.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    app.queue_file_pick("picture", FileOperation::Camera(CameraPick::Replacement { params: json!({"mode": "custom", "ids": [id_a]}) }));
    let ticket = app.pending_files.last().unwrap().ticket;
    app.session.execute("file.new", &json!({})).unwrap();
    let uid_b = app.session.active().unwrap().uid;
    let id_b = app.session.execute("insert.cameo", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(id_b, id_a, "the two fresh decks give their Cameos the same id");
    deliver(&files, ticket, "replacement.png", png());
    app.take_file_answers();
    let status = app.status.as_ref().map(|(t, _)| t.clone()).unwrap_or_default();
    let mode = |uid: u64| {
        let st = app.session.documents().iter().find(|d| d.uid == uid).expect("document");
        st.doc
            .slides
            .iter()
            .flat_map(|s| s.shapes.iter())
            .find(|s| s.is_cameo())
            .and_then(|s| s.cameo.as_ref())
            .and_then(|c| c.background.as_ref())
            .map(|b| b.mode)
    };
    assert_eq!(mode(uid_a), Some(deckcraft_model::CameraBackgroundMode::Custom), "{status}");
    assert_eq!(mode(uid_b), None, "the deck switched to is untouched: {status}");
    assert_eq!(app.session.active().unwrap().uid, uid_b, "the view stays on the document the user switched to");
}
