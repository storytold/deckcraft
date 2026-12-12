//! Home › New Slide › Reuse Slides…: the dialog lists the slides of the picked file and inserts the
//! ticked ones; what is inserted is what was listed, and a failed insert keeps the dialog open.

use std::path::Path;
use std::sync::Arc;

use craft::host::{Files, ScriptedFiles, WriteIntent};
use deckcraft_engine::Session;
use egui_kittest::Harness;
use serde_json::{Value, json};

use crate::{Services, SlideApp};

fn deck_bytes(titles: &[&str]) -> Vec<u8> {
    let mut s = Session::with_new();
    for t in titles {
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": t})).unwrap();
    }
    // Drop the new deck's empty first slide, so slide `i` is `titles[i]`.
    s.execute("slide.delete", &json!({"index": 0})).unwrap();
    deckcraft_engine::cmd::file::save_bytes(&s.doc().unwrap().doc, "deckcraft").unwrap()
}

fn harness(files: &Arc<ScriptedFiles>) -> Harness<'static, SlideApp> {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    let builder = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0);
    let files = Arc::clone(files);
    // PLAN: assumed sh.A11 harness_with(session, services, builder, adjust) -> Harness<'static, SlideApp> (shell-w11)
    let mut h = crate::test_harness::harness_with(s, Services::default(), builder, move |platform| {
        platform.host = platform.host.with_files(files);
    });
    h.run_steps(3);
    h
}

fn titles(h: &Harness<'_, SlideApp>) -> Vec<String> {
    h.state().session.active().unwrap().doc.slides.iter().map(|s| s.title()).collect()
}

fn control(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let ctx = h.ctx.clone();
    let (request, _) = craft::automation::control::ControlRequest::new(method, params);
    match crate::control::handle(h.state_mut(), &ctx, &request) {
        craft::automation::control::Reply::Done(answer) => assert!(answer["ok"].as_bool().unwrap_or(false), "{answer}"),
        _ => panic!("a dialog request must answer directly"),
    }
}

fn open_dialog(h: &mut Harness<'_, SlideApp>) {
    // PLAN: assumed control arm app.reuseSlidesDialog {path: string, keepFormatting?: bool} (shell-w5)
    // PLAN: assumed fn begin_reuse(&mut self, path: String, keep: bool) (shell-w6)
    control(h, "app.reuseSlidesDialog", json!({"path": "/tmp/src.deckcraft"}));
    h.run_steps(3);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "reuseSlides"));
}

fn press_insert(h: &mut Harness<'_, SlideApp>, ticked: &[usize]) {
    control(h, "ui.dialog.set", json!({"dialog": "top", "field": "ticked", "value": ticked}));
    control(h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(4);
}

#[test]
fn inserts_the_ticked_slides_and_closes() {
    let source = ["Alpha", "Beta", "Gamma"];
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&source)));
    let mut h = harness(&files);
    let mut expected = titles(&h);
    expected.extend([source[0].to_owned(), source[2].to_owned()]);
    open_dialog(&mut h);
    press_insert(&mut h, &[0, 2]);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    assert_eq!(titles(&h), expected);
}

#[test]
fn inserts_what_was_listed_even_if_the_file_changed_meanwhile() {
    let listed = ["Alpha", "Beta"];
    let replaced = ["Other", "Beta"];
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&listed)));
    let mut h = harness(&files);
    let mut expected = titles(&h);
    expected.push(listed[0].to_owned());
    open_dialog(&mut h);
    files.write(Path::new("/tmp/src.deckcraft"), &deck_bytes(&replaced), WriteIntent::Save).unwrap();
    press_insert(&mut h, &[0]);
    assert_eq!(titles(&h), expected, "insertion uses the listed snapshot despite replacement bytes");
}

#[test]
fn inserts_into_the_presentation_the_picker_was_opened_for() {
    let source = ["Alpha"];
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&source)));
    let mut h = harness(&files);
    let mut expected = titles(&h);
    expected.push(source[0].to_owned());
    open_dialog(&mut h);
    let first = h.state().session.active().unwrap().uid;
    // Another presentation becomes active while the dialog is open.
    h.state_mut().session.execute("file.new", &json!({})).unwrap();
    let second = h.state().session.active().unwrap().uid;
    assert_ne!(first, second);
    let second_before = titles(&h);
    press_insert(&mut h, &[0]);
    assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
    let s = &h.state().session;
    let doc = |uid: u64| s.documents().iter().find(|d| d.uid == uid).unwrap();
    assert_eq!(doc(first).doc.slides.iter().map(|slide| slide.title()).collect::<Vec<_>>(), expected, "inserted where the picker was opened");
    assert_eq!(titles(&h), second_before, "the other presentation is untouched");
    assert_eq!(s.active().unwrap().uid, second, "the view stays on the presentation the user moved to");
}

#[test]
fn nothing_is_inserted_once_that_presentation_is_closed() {
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&["Alpha"])));
    let mut h = harness(&files);
    open_dialog(&mut h);
    h.state_mut().session.execute("file.new", &json!({})).unwrap();
    h.state_mut().session.close_document(0);
    let remaining = h.state().session.documents().iter().map(|doc| doc.uid).collect::<Vec<_>>();
    let unchanged = titles(&h);
    press_insert(&mut h, &[0]);
    assert_eq!(h.state().session.documents().iter().map(|doc| doc.uid).collect::<Vec<_>>(), remaining);
    assert_eq!(titles(&h), unchanged, "a closed target never redirects insertion to the active presentation");
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "reuseSlides"), "the held refusal keeps the dialog open");
}

use crate::thumb_source::ThumbKey;
use craft::ui::primitives::{ThumbnailOptions, Thumbnails};

/// The picker's store with no worker lanes, made before the dialog opens: each frame renders
/// one picture inline, so the frames stepped decide what is rendered.
fn inline_store(h: &Harness<'_, SlideApp>) -> Thumbnails<ThumbKey> {
    Thumbnails::in_context(&h.ctx, crate::thumb_source::REUSE_STORE, ThumbnailOptions::new().lanes(0))
}

/// The pictures held once `frames` more frames have run, each checked to be a picture.
fn pictures_after(h: &mut Harness<'_, SlideApp>, store: &Thumbnails<ThumbKey>, frames: usize) -> Vec<ThumbKey> {
    h.run_steps(frames);
    let stats = store.cache().statistics(&h.ctx);
    // A slide drawn at the smallest thumbnail size still holds this much; an empty entry holds none.
    assert!(stats.bytes >= stats.entries * 16 * 9 * 4, "every entry is a picture: {} bytes for {}", stats.bytes, stats.entries);
    let mut keys = Vec::new();
    store.retain(&h.ctx, |key| {
        keys.push(*key);
        true
    });
    keys
}

/// The file's slide ids in file order.
fn ids_of(bytes: &[u8]) -> Vec<deckcraft_model::SlideId> {
    let doc = deckcraft_engine::cmd::file::open_presentation("src.deckcraft", bytes).unwrap();
    doc.slides.iter().map(|slide| slide.id).collect()
}

#[test]
fn each_listed_slide_shows_its_picture_from_the_picked_file() {
    let source = ["Alpha", "Beta", "Gamma"];
    let bytes = deck_bytes(&source);
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", bytes.clone()));
    let mut h = harness(&files);
    let store = inline_store(&h);
    open_dialog(&mut h);
    let mut held = pictures_after(&mut h, &store, 12);
    held.sort_by_key(|key| format!("{key:?}"));
    let mut expected: Vec<_> = ids_of(&bytes).into_iter().map(ThumbKey::Slide).collect();
    expected.sort_by_key(|key| format!("{key:?}"));
    assert_eq!(held, expected, "one picture per listed slide, keyed by the picked file's slides");
    // Ticking still decides what is inserted.
    let mut after = titles(&h);
    after.push(source[1].to_owned());
    press_insert(&mut h, &[1]);
    assert_eq!(titles(&h), after);
}

#[test]
fn only_the_rows_in_view_get_pictures_of_their_own_slides() {
    // The file's last slide moved to the front: its rows are no longer in id order, so a picture
    // keyed by anything but the row's place in the file shows up here.
    let mut s = Session::with_new();
    for n in 1..=40 {
        s.execute("slide.new", &json!({"layout": "titleAndContent", "title": format!("Slide {n}")})).unwrap();
    }
    s.execute("slide.delete", &json!({"index": 0})).unwrap();
    s.execute("slide.move", &json!({"from": 39, "to": 0})).unwrap();
    let bytes = deckcraft_engine::cmd::file::save_bytes(&s.doc().unwrap().doc, "deckcraft").unwrap();
    let ids = ids_of(&bytes);
    assert!(ids[0] > ids[1], "the first slide's id is not the smallest");
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", bytes));
    let mut h = harness(&files);
    let store = inline_store(&h);
    open_dialog(&mut h);
    let held = pictures_after(&mut h, &store, 60);
    assert!((6..=12).contains(&held.len()), "{} pictures for 40 slides with about 8 rows in view", held.len());
    assert!(held.contains(&ThumbKey::Slide(ids[0])), "the first row shows the file's first slide");
    let in_view: Vec<_> = ids[..12].iter().copied().map(ThumbKey::Slide).collect();
    assert!(held.iter().all(|key| in_view.contains(key)), "only slides near the top are drawn: {held:?}");
}

#[test]
fn the_pictures_leave_with_the_dialog() {
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&["Alpha", "Beta"])));
    let mut h = harness(&files);
    let store = inline_store(&h);
    for close in ["ui.dialog.cancel", "ui.dialog.close", "ui.dialog.confirm"] {
        open_dialog(&mut h);
        assert_eq!(pictures_after(&mut h, &store, 8).len(), 2);
        control(&mut h, close, json!({"dialog": "top"}));
        h.run_steps(4);
        assert!(crate::dialogs::open_keys(&h.ctx).is_empty(), "{close} closes the picker");
        assert_eq!(store.cache().statistics(&h.ctx).entries, 0, "{close}: the picker's pictures are dropped");
    }
}

#[test]
fn a_refused_insert_keeps_the_pictures_with_the_dialog() {
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&["Alpha", "Beta"])));
    let mut h = harness(&files);
    let store = inline_store(&h);
    open_dialog(&mut h);
    assert_eq!(pictures_after(&mut h, &store, 8).len(), 2);
    // Nothing ticked: Insert is refused and the dialog stays.
    press_insert(&mut h, &[]);
    assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "reuseSlides"));
    assert_eq!(pictures_after(&mut h, &store, 2).len(), 2, "the open dialog keeps its pictures");
}
