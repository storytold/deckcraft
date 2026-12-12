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

/// The picker's pictures: the keys held, once every row in view has its picture.
fn pictures(h: &mut Harness<'_, SlideApp>) -> Vec<crate::thumb_source::ThumbKey> {
    let store = crate::thumb_source::reuse_thumbnails(&h.ctx);
    // Rendering runs on worker lanes: step until nothing new arrives.
    let mut last = usize::MAX;
    for _ in 0..200 {
        h.run_steps(2);
        let held = store.cache().statistics(&h.ctx).entries;
        if held == last && held > 0 {
            break;
        }
        last = held;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut keys = Vec::new();
    store.retain(&h.ctx, |key| {
        keys.push(*key);
        true
    });
    keys
}

fn source_ids(titles: &[&str]) -> Vec<deckcraft_model::SlideId> {
    let doc = deckcraft_engine::cmd::file::open_presentation("src.deckcraft", &deck_bytes(titles)).unwrap();
    doc.slides.iter().map(|slide| slide.id).collect()
}

#[test]
fn each_listed_slide_shows_its_picture_from_the_picked_file() {
    let source = ["Alpha", "Beta", "Gamma"];
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&source)));
    let mut h = harness(&files);
    open_dialog(&mut h);
    let mut held = pictures(&mut h);
    let mut expected = source_ids(&source);
    held.sort_by_key(|key| format!("{key:?}"));
    expected.sort_by_key(|id| format!("{:?}", crate::thumb_source::ThumbKey::Slide(*id)));
    assert_eq!(held, expected.into_iter().map(crate::thumb_source::ThumbKey::Slide).collect::<Vec<_>>(), "one picture per listed slide");
    // Ticking still decides what is inserted.
    let mut titles_after = titles(&h);
    titles_after.push(source[1].to_owned());
    press_insert(&mut h, &[1]);
    assert_eq!(titles(&h), titles_after);
}

#[test]
fn only_the_rows_in_view_get_pictures() {
    let names: Vec<String> = (1..=40).map(|n| format!("Slide {n}")).collect();
    let source: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&source)));
    let mut h = harness(&files);
    open_dialog(&mut h);
    let held = pictures(&mut h).len();
    assert!(held > 0 && held <= 12, "{held} pictures for 40 slides with about 8 rows in view");
}

#[test]
fn the_pictures_leave_with_the_dialog() {
    let files = Arc::new(ScriptedFiles::new().with_file("/tmp/src.deckcraft", deck_bytes(&["Alpha", "Beta"])));
    let mut h = harness(&files);
    let store = crate::thumb_source::reuse_thumbnails(&h.ctx);
    for close in ["ui.dialog.cancel", "ui.dialog.close", "ui.dialog.confirm"] {
        open_dialog(&mut h);
        assert_eq!(pictures(&mut h).len(), 2);
        control(&mut h, close, json!({"dialog": "top"}));
        h.run_steps(4);
        assert!(crate::dialogs::open_keys(&h.ctx).is_empty(), "{close} closes the picker");
        assert_eq!(store.cache().statistics(&h.ctx).entries, 0, "{close}: the picker's pictures are dropped");
    }
}
