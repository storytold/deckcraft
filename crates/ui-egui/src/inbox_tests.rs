//! #414: a browser file pick finishes on the document, slide and operation that started it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use craft::host::{PickId, Picked, ScriptedFiles};
use craft::platform::open::DroppedFile;
use craft::ui::runtime::commands::{CommandRef, FirePhase, FireSource, Fired};

use deckcraft_model::ShapeKind;
use serde_json::json;

use super::{Services, SlideApp};
use crate::Session;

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

/// Change Picture retains both shape ids and the target place for browser Contents answers.
#[test]
fn change_picture_replaces_the_picture_selected_when_the_dialog_opened() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect width='4' height='4'/></svg>".to_vec();
    let media_of = |app: &SlideApp, id: u64| {
        app.session.documents()[0].doc.slides[0]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Picture { fill } if u64::from(s.id.0) == id => Some(fill.media),
                _ => None,
            })
            .expect("picture")
    };
    for movement in 0..3 {
        let (mut h, files) = setup();
        let app = h.state_mut();
        let data = deckcraft_engine::cmd::base64_encode(&png());
        let a = app.session.execute("insert.picture", &json!({"name": "a.png", "data": data})).unwrap()["id"].as_u64().unwrap();
        let b = app.session.execute("insert.picture", &json!({"name": "b.png", "data": data})).unwrap()["id"].as_u64().unwrap();
        let (a_before, b_before) = (media_of(app, a), media_of(app, b));
        app.session.execute("edit.select", &json!({"ids": [a]})).unwrap();
        app.run("app.changePictureDialog", json!({})).unwrap();
        let ticket = app.pending_files[0].ticket;
        assert_eq!(files.requests()[0].purpose, "picture");
        app.session.execute("edit.select", &json!({"ids": [b]})).unwrap();
        if movement == 1 {
            app.session.execute("slide.new", &json!({})).unwrap();
        } else if movement == 2 {
            app.session.execute("file.new", &json!({})).unwrap();
        }
        let active = app.session.active_index();
        let selection = app.session.active().unwrap().selection.clone();
        deliver(&files, ticket, "new.svg", svg.clone());
        app.take_file_answers();
        assert_ne!(media_of(app, a), a_before, "the original picture is replaced");
        assert_eq!(media_of(app, b), b_before, "the later selection is left alone");
        assert_eq!(app.session.active_index(), active);
        assert_eq!(app.session.active().unwrap().selection, selection);
    }
}

#[test]
fn a_transition_sound_goes_to_the_slides_selected_when_the_dialog_opened() {
    for later in [&[0usize][..], &[2]] {
        let (mut h, files) = setup();
        let app = h.state_mut();
        app.session.execute("slide.new", &json!({})).unwrap();
        app.session.execute("slide.new", &json!({})).unwrap();
        let ids: Vec<_> = app.session.active().unwrap().doc.slides.iter().map(|s| s.id).collect();
        app.session.execute("slide.go", &json!({"index": 0})).unwrap();
        app.session.active_mut().unwrap().selection.slides = vec![ids[0], ids[1]];
        app.pick_transition_sound();
        let ticket = app.pending_files[0].ticket;
        app.session.execute("slide.go", &json!({"index": later[0]})).unwrap();
        app.session.active_mut().unwrap().selection.slides = later.iter().map(|&i| ids[i]).collect();
        let selection = app.session.active().unwrap().selection.clone();
        deliver(&files, ticket, "chime.wav", wav());
        app.take_file_answers();
        let sounds: Vec<_> =
            app.session.active().unwrap().doc.slides.iter().map(|s| s.transition.as_ref().is_some_and(|t| t.sound.is_some())).collect();
        assert_eq!(sounds, [true, true, false]);
        assert_eq!(app.session.active().unwrap().selection, selection);
    }
}

/// A0 → picker → A1 with selection → B → answer/insert must leave both views intact.
#[test]
fn reuse_slides_uses_the_nonblocking_dialog() {
    let mut source = Session::with_new();
    source.execute("slide.new", &json!({"title": "From elsewhere"})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "deckcraft").unwrap();
    let params = json!({"name": "source.deckcraft", "data": deckcraft_engine::cmd::base64_encode(&bytes)});
    for switch_document in [false, true] {
        let (mut h, files) = setup();
        let app = h.state_mut();
        let first = app.session.active().unwrap().current_slide().unwrap().id;
        app.session.execute("slide.new", &json!({})).unwrap();
        let shape = app.session.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 100, 80]})).unwrap()["id"].clone();
        let second = app.session.active().unwrap().current_slide().unwrap().id;
        app.session.execute("slide.go", &json!({"index": 0})).unwrap();
        app.run("app.reuseSlidesDialog", json!({})).unwrap();
        let ticket = app.pending_files[0].ticket;
        assert!(app.reuse_target.is_none(), "no slides are offered before the file arrives");
        app.session.execute("slide.go", &json!({"index": 1})).unwrap();
        app.session.execute("edit.select", &json!({"ids": [shape]})).unwrap();
        app.session.active_mut().unwrap().selection.slides = vec![second];
        let mut saved_a = app.session.active().unwrap().selection.clone();
        if switch_document {
            app.session.execute("file.new", &json!({})).unwrap();
            app.session.execute("shape.insert", &json!({"preset": "ellipse", "rect": [10, 10, 50, 50]})).unwrap();
        }
        let active = app.session.active_index();
        let saved_view = app.session.active().unwrap().selection.clone();
        deliver(&files, ticket, "source.deckcraft", bytes.clone());
        app.take_file_answers();
        assert!(app.reuse_target.is_some(), "the deferred file is offered for reuse");
        app.reuse_slides(&params, false, &[1]).unwrap();
        assert_eq!(app.session.active_index(), active);
        let st = &app.session.documents()[0];
        assert_eq!(st.doc.slides.len(), 3);
        assert_eq!(st.doc.slides[0].id, first);
        assert_eq!(st.doc.slides[1].title(), "From elsewhere");
        assert_eq!(st.current_slide().unwrap().id, second);
        saved_a.slide = st.doc.slide_index(second).unwrap();
        assert_eq!(st.selection, saved_a, "restore the target's complete selection by slide identity");
        if switch_document {
            assert_eq!(app.session.active().unwrap().selection, saved_view);
            app.session.set_active(0);
            assert_eq!(app.session.active().unwrap().current_slide().unwrap().id, second);
        }
    }
}

/// #3255: Reuse Slides tells the user how many links to slides that were not reused it removed,
/// in a counted message the catalogs translate, whether the slides go to the window in view or to
/// another one; with none removed it doesn't mention links.
#[test]
fn reuse_slides_reports_links_removed_to_slides_left_behind() {
    let mut source = Session::with_new();
    source.execute("slide.new", &json!({})).unwrap();
    source.execute("slide.new", &json!({"title": "Left behind"})).unwrap();
    for index in [0, 1] {
        source.execute("slide.go", &json!({"index": index})).unwrap();
        let shape = source.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 100, 80]})).unwrap()["id"].clone();
        source.execute("insert.hyperlink", &json!({"id": shape, "slide": 2})).unwrap();
    }
    let bytes = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "deckcraft").unwrap();
    let params = json!({"name": "source.deckcraft", "data": deckcraft_engine::cmd::base64_encode(&bytes)});
    for switch_document in [false, true] {
        for (picked, lost) in [(&[0usize][..], 1u64), (&[0, 1], 2), (&[2], 0)] {
            let (mut h, files) = setup();
            let app = h.state_mut();
            app.run("app.reuseSlidesDialog", json!({})).unwrap();
            let ticket = app.pending_files[0].ticket;
            if switch_document {
                app.session.execute("file.new", &json!({})).unwrap();
            }
            deliver(&files, ticket, "source.deckcraft", bytes.clone());
            app.take_file_answers();
            app.reuse_slides(&params, false, picked).unwrap();
            let shown = app.status_message.clone().unwrap();
            let english = shown.english();
            match shown {
                crate::i18n::Message::Count(n, ..) if lost > 0 => assert!(n == lost && english.contains("link"), "picked {picked:?}: {english}"),
                _ => assert!(lost == 0 && !english.contains("link"), "switch {switch_document}, picked {picked:?}: {english}"),
            }
        }
    }
}

/// #3343: zooms whose link still works are not among the removed links; the status says that the
/// show no longer comes back from them, beside a link that was removed.
#[test]
fn reuse_slides_tells_a_removed_link_from_a_zoom_that_no_longer_returns() {
    let mut source = Session::with_new();
    for _ in 0..4 {
        source.execute("slide.new", &json!({})).unwrap();
    }
    // Two parts of two slides, zoomed to from slide 0, which also links to the last slide.
    source.execute("section.add", &json!({"name": "First", "at": 1})).unwrap();
    source.execute("section.add", &json!({"name": "Second", "at": 3})).unwrap();
    source.execute("slide.go", &json!({"index": 0})).unwrap();
    source.execute("insert.zoom", &json!({"kind": "section", "sections": [1, 2]})).unwrap();
    let zooms = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "deckcraft").unwrap();
    let shape = source.execute("shape.insert", &json!({"preset": "rect", "rect": [20, 20, 100, 80]})).unwrap()["id"].clone();
    source.execute("insert.hyperlink", &json!({"id": shape, "slide": 4})).unwrap();
    let zooms_and_link = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "deckcraft").unwrap();
    for (bytes, picked, expected) in [
        (&zooms, &[0usize, 1, 3][..], "2 zooms no longer return to their slides"),
        (&zooms, &[0, 1, 2, 3], "1 zoom no longer returns to its slide"),
        (&zooms, &[0, 1, 2, 3, 4], "Inserted 5 slides"),
        (&zooms_and_link, &[0, 1, 2, 3], "Removed 1 link to a slide that was not reused · 1 zoom no longer returns to its slide"),
    ] {
        let (mut h, _) = setup();
        let app = h.state_mut();
        let params = json!({"name": "source.deckcraft", "data": deckcraft_engine::cmd::base64_encode(bytes)});
        app.reuse_slides(&params, false, picked).unwrap();
        assert_eq!(app.status_message.clone().unwrap().english(), expected, "picked {picked:?}");
    }
}

/// #3342: pasting into another presentation says which links were removed; inside one nothing is.
#[test]
fn paste_reports_links_removed_in_another_presentation() {
    let (mut h, _) = setup();
    let app = h.state_mut();
    app.run("slide.new", json!({})).unwrap();
    app.run("slide.go", json!({"index": 0})).unwrap();
    let shape = app.run("shape.insert", json!({"preset": "rect", "rect": [20, 20, 100, 80], "text": "Go"})).unwrap()["id"].clone();
    app.run("insert.hyperlink", json!({"id": shape, "slide": 1})).unwrap();
    app.run("edit.select", json!({"ids": [shape]})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    for (id, params) in [("edit.paste", json!({})), ("edit.pasteSpecial", json!({"as": "keepSource"}))] {
        app.set_status(String::new());
        app.run_paste(id, params.clone()).unwrap();
        assert!(app.status_message.is_none(), "{id}, same presentation");
    }
    app.run("file.new", json!({})).unwrap();
    for (id, params) in [("edit.paste", json!({})), ("edit.pasteSpecial", json!({"as": "keepSource"}))] {
        app.set_status(String::new());
        app.run_paste(id, params).unwrap();
        assert_eq!(app.status_message.clone().unwrap().english(), "Removed 1 link to a slide that was not pasted", "{id}");
    }
    // A key or menu item can carry its parameters.
    for (id, params) in [("edit.paste", json!({"text": "Go"})), ("edit.pasteSpecial", json!({"as": "destinationTheme"}))] {
        let app = h.state_mut();
        app.set_status(String::new());
        app.run("edit.deselect", json!({})).unwrap();
        let command = CommandRef::with_params(id, params);
        let ctx = h.ctx.clone();
        h.state_mut().fire(&ctx, &Fired::new(command, FireSource::Menu, FirePhase::Press, 0.0));
        assert_eq!(h.state().status_message.clone().unwrap().english(), "Removed 1 link to a slide that was not pasted", "{id} fired");
    }
}

#[test]
fn an_immediate_dialog_cancel_changes_nothing_and_releases_the_slot() {
    let (mut h, files) = setup();
    let app = h.state_mut();
    app.run("app.insertPictureDialog", json!({})).unwrap();
    files.answer_to(app.pending_files[0].ticket, Picked::Cancelled);
    app.take_file_answers();
    app.take_file_answers();
    assert!(app.pending_files.is_empty());
    assert_eq!(files.requests().len(), 1, "cancellation never reopens the picker");
    assert!(app.session.active().unwrap().doc.media.is_empty());
    app.run("app.insertPictureDialog", json!({})).unwrap();
    assert_eq!(files.requests().len(), 2, "a new user request is independent");
}

#[test]
fn async_only_dialogs_apply_diagram_pictures_themes_and_comparisons() {
    let (mut h, files) = setup();
    let app = h.state_mut();
    app.session.execute("insert.smartArt", &json!({"kind": "pictureCaption", "items": ["Lake", "Hill"]})).unwrap();
    app.run("app.smartArtPictureDialog", json!({"index": 0})).unwrap();
    deliver(&files, app.pending_files[0].ticket, "lake.png", png());
    app.take_file_answers();
    let diagram = app.session.active().unwrap().current_slide().unwrap().shapes.iter().find_map(|s| s.diagram.as_ref()).unwrap();
    assert!(diagram.nodes[0].picture.is_some());
    assert!(diagram.nodes[1].picture.is_none());

    let mut source = Session::with_new();
    source.execute("design.fonts", &json!({"major": "Lato", "minor": "Lato"})).unwrap();
    let theme = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "pptx").unwrap();
    app.run("app.browseThemeDialog", json!({})).unwrap();
    deliver(&files, app.pending_files[0].ticket, "brand.pptx", theme);
    app.take_file_answers();
    assert_eq!(app.session.active().unwrap().doc.masters[0].theme.fonts.major.latin, "Lato");

    source.execute("slide.new", &json!({"title": "Revised"})).unwrap();
    let revised = deckcraft_engine::cmd::file::save_bytes(&source.doc().unwrap().doc, "deckcraft").unwrap();
    app.run("app.compareDialog", json!({})).unwrap();
    deliver(&files, app.pending_files[0].ticket, "revised.deckcraft", revised);
    app.take_file_answers();
    let changes = app.session.execute("review.revisions", &json!({})).unwrap();
    assert!(!changes["changes"].as_array().unwrap().is_empty());
}
