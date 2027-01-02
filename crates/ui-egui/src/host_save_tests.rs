//! The web build framed by a page that keeps the files (`?host=parent`): what Save, Save As,
//! the exports and Print hand that page, under which name, and whether it is a new file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use craft::host::{FileError, Files, PendingPick, PickId, PickRequest, Picked, ScriptedFiles, WriteIntent};
use deckcraft_engine::DocState;
use egui_kittest::kittest::Queryable as _;

use serde_json::json;

use super::{Services, SlideApp};
use crate::{Session, save_origin};

type Got = Arc<ScriptedFiles>;

/// The file service the app sees: [`ScriptedFiles`] behind it, which records each save or write
/// with the document it came from. The page's callback takes that origin the same way
/// ([`save_origin::take`]), but ScriptedFiles never calls a page, so this stands in for it.
struct Origins {
    inner: Got,
    /// Each save or write, as (file name, the uid of the document it came from if any).
    seen: Mutex<Vec<(String, Option<u64>)>>,
}

impl Origins {
    fn note(&self, name: &str) {
        let uid = save_origin::take().map(|origin| origin.uid);
        self.seen.lock().unwrap().push((name.to_string(), uid));
    }
}

impl Files for Origins {
    fn pick(&self, request: PickRequest) -> PickId {
        self.inner.pick(request)
    }
    fn take_answer(&self, id: PickId) -> Option<Picked> {
        self.inner.take_answer(id)
    }
    fn forget(&self, id: PickId) {
        self.inner.forget(id)
    }
    fn pending_pick(&self) -> Option<PendingPick> {
        self.inner.pending_pick()
    }
    fn read_metadata(&self, path: &Path) -> Result<(bool, u64), FileError> {
        self.inner.read_metadata(path)
    }
    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.inner.read(path)
    }
    fn write(&self, path: &Path, bytes: &[u8], intent: WriteIntent) -> Result<bool, FileError> {
        self.note(&path.file_name().unwrap_or_default().to_string_lossy());
        self.inner.write(path, bytes, intent)
    }
    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        self.inner.last_folder(purpose)
    }
    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        self.note(request.file_name.as_deref().unwrap_or_default());
        self.inner.save(request, bytes)
    }
    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }
    fn browser_saves(&self) -> bool {
        self.inner.browser_saves()
    }
    fn saves_to_page(&self) -> bool {
        self.inner.saves_to_page()
    }
    fn answer_next(&self, picked: Picked) -> Result<(), FileError> {
        self.inner.answer_next(picked)
    }
}

/// A hosted app whose file service records the document each save came from.
fn recording_app(files: ScriptedFiles) -> (egui_kittest::Harness<'static, SlideApp>, Got, Arc<Origins>) {
    let got = Arc::new(files);
    let seen = Arc::new(Origins { inner: got.clone(), seen: Mutex::new(Vec::new()) });
    let installed: Arc<dyn Files> = seen.clone();
    let mut h = crate::test_harness::harness_with(Session::new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
        platform.host = platform.host.with_files(installed)
    });
    h.state_mut().start_for_host().unwrap();
    (h, got, seen)
}

/// Installs the hosted file service through the app's framework harness.
fn host_app(fail: bool) -> (egui_kittest::Harness<'static, SlideApp>, Got) {
    let files = if fail {
        ScriptedFiles::answering([Picked::Failed("the page is gone".into())]).in_browser().hosted()
    } else {
        ScriptedFiles::new().in_browser().hosted().saving_suggested()
    };
    host_app_with(files)
}

fn host_app_with(files: ScriptedFiles) -> (egui_kittest::Harness<'static, SlideApp>, Got) {
    let files = Arc::new(files);
    host_app_with_files(files)
}

fn host_app_with_files(files: Got) -> (egui_kittest::Harness<'static, SlideApp>, Got) {
    let installed = files.clone();
    let mut h = crate::test_harness::harness_with(Session::new(), Services::default(), egui_kittest::Harness::builder(), move |platform| {
        platform.host = platform.host.with_files(installed)
    });
    h.state_mut().start_for_host().unwrap();
    (h, files)
}

/// A .pptx with `slides` slides, as the page would send it.
fn pptx(slides: usize) -> Vec<u8> {
    let mut s = Session::with_new();
    while s.doc().unwrap().doc.slides.len() < slides {
        s.execute("slide.new", &json!({})).unwrap();
    }
    deckcraft_engine::cmd::file::save_bytes(&s.doc().unwrap().doc, "pptx").unwrap()
}

fn edit(app: &mut SlideApp) {
    app.session.execute("slide.new", &json!({})).unwrap();
    assert!(app.session.active().unwrap().is_dirty());
}

fn calls(got: &Got) -> Vec<(String, bool)> {
    got.requests().into_iter().map(|r| (r.file_name.unwrap_or_default(), r.save_as)).collect()
}

fn path(app: &SlideApp) -> Option<String> {
    app.session.active().and_then(|d| d.path.clone())
}

/// The bug this prevents: Save of a .pptx the page sent came back as `<name>.deckcraft`. Save
/// hands the page the opened file under its own name and format; Save As
/// says it is a new file and becomes the file the next Save writes.
#[test]
fn host_saves_go_back_to_the_opened_file() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("Lecture 3.pptx"), &pptx(2));
    assert_eq!(app.session.documents().len(), 1, "the untouched blank presentation gave way");
    edit(app);
    app.save();
    assert!(!app.session.active().unwrap().is_dirty());
    edit(app);
    app.save_as_dialog("deckcraft");
    assert!(app.session.active().unwrap().is_dirty(), "a .deckcraft is saved only once the page confirms it");
    edit(app);
    app.save();
    let names = [("Lecture 3.pptx", false), ("Lecture 3.deckcraft", true), ("Lecture 3.deckcraft", false)];
    assert_eq!(calls(&got), names.map(|(n, s)| (n.to_string(), s)));
    // The first save is a .pptx that reopens with the edit in it.
    let first = got.file(Path::new(names[0].0)).unwrap();
    assert!(first.windows(20).any(|w| w == b"ppt/presentation.xml"), "Save writes PowerPoint, not .deckcraft");
    let reopened = deckcraft_engine::cmd::file::loaded_file("Lecture 3.pptx", &first).unwrap();
    assert_eq!(reopened.doc.slides.len(), 3);
}

/// The host bridge marks a `.deckcraft` saved when the page confirms it stored the posted bytes
/// (here applied as the bridge applies it). Until then the presentation is unsaved, and an edit
/// made after the save stays unsaved once it is confirmed.
#[test]
fn a_deckcraft_save_waits_for_the_page_to_confirm_it() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    edit(app);
    let uid = app.session.active().unwrap().uid;
    let posted = app.session.active().unwrap().doc.clone();
    app.save_as_dialog("deckcraft");
    let sent = calls(&got);
    let [(name, true)] = sent.as_slice() else { panic!("one Save As to the page: {sent:?}") };
    assert_eq!(path(app).as_deref(), Some(name.as_str()), "the file is the page's from the moment it takes the bytes");
    assert!(app.session.active().unwrap().is_dirty(), "unconfirmed: still unsaved");
    assert!(app.session.confirm_saved(uid, posted, 1));
    assert!(!app.session.active().unwrap().is_dirty(), "confirmed: saved");
    edit(app);
    assert!(app.session.active().unwrap().is_dirty(), "an edit after the confirmed save is unsaved");
}

/// A presentation the page never sent is a new file, as Save As: the page must not overwrite a
/// file of the same name. The next Save goes back to it.
#[test]
fn host_save_of_an_untitled_presentation_is_save_as() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    let name = format!("{}.deckcraft", app.session.active().unwrap().title());
    edit(app);
    app.save();
    edit(app);
    app.save();
    assert_eq!(calls(&got), [(name.clone(), true), (name, false)]);
}

/// A presentation the user dropped (or picked with File › Open) didn't come from the page, so
/// its name isn't one the page holds: Save makes a new file.
#[test]
fn a_file_the_page_never_sent_saves_as_a_new_file() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_or_insert_bytes("dropped.pptx", pptx(1));
    app.save();
    assert_eq!(calls(&got), [("dropped.deckcraft".to_string(), true)]);
}

/// The page confirms a presentation's save as the document it came from, at the time it was
/// posted. With two documents of identical content open, a save of the second (even while the
/// first is the active one) names the second, and only the second.
#[test]
fn a_save_is_bound_to_the_document_it_saves_not_the_active_one() {
    let (mut h, got, seen) = recording_app(ScriptedFiles::new().in_browser().hosted().saving_suggested());
    let app = h.state_mut();
    edit(app);
    let first = app.session.active().unwrap().uid;
    let twin = app.session.active().unwrap().doc.as_ref().clone();
    app.session.add_document(DocState::new(twin, None, "Twin".into()));
    let second = app.session.active().unwrap().uid;
    assert_ne!(first, second);
    app.session.set_active(0);
    app.save_document(second);
    app.save_document(first);
    let names: Vec<String> = calls(&got).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 2, "one save each: {names:?}");
    let origins: Vec<Option<u64>> = seen.seen.lock().unwrap().iter().map(|(_, uid)| *uid).collect();
    assert_eq!(origins, [Some(second), Some(first)], "each save names its own document");
    assert_eq!(seen.seen.lock().unwrap()[0].0, "Twin.deckcraft");
}

/// An export and a print copy name no document: the page can't confirm a presentation through
/// them. Nothing is left behind for the next save, which names its document again.
#[test]
fn an_export_or_print_copy_names_no_document_and_leaves_none_behind() {
    let (mut h, _got, seen) = recording_app(ScriptedFiles::new().in_browser().hosted().saving_suggested());
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    let uid = app.session.active().unwrap().uid;
    edit(app);
    assert!(app.export_as("deckcraft", json!({})));
    assert!(app.print_pdf(json!({})));
    assert!(save_origin::take().is_none(), "nothing is left after a copy");
    app.save();
    let origins = seen.seen.lock().unwrap().clone();
    assert_eq!(
        origins,
        [("deck.deckcraft".to_string(), None), ("deck.pdf".to_string(), None), ("deck.pptx".to_string(), Some(uid))],
        "copies name no document; the presentation's own Save does"
    );
}

/// Exports and Print are copies: named after the presentation, not a new file, and the
/// presentation keeps its own file and its unsaved changes.
#[test]
fn host_exports_and_print_are_copies() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    assert!(app.export_as("pdf", json!({})));
    assert!(app.print_pdf(json!({})));
    assert_eq!(calls(&got), [("deck.pdf".to_string(), false), ("deck.pdf".to_string(), false)]);
    assert!(app.session.active().unwrap().is_dirty());
    assert_eq!(path(app).as_deref(), Some("deck.pptx"));
}

/// The page not getting the file is a failed save: the presentation keeps its changes.
#[test]
fn a_host_save_that_fails_leaves_the_presentation_unsaved() {
    let (mut h, _) = host_app(true);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    app.save();
    assert!(app.session.active().unwrap().is_dirty());
    assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("Couldn't save deck.pptx")));
}

/// A failed save's message is filled in the interface language where it shows, while the control
/// channel keeps the English text (#2110).
#[test]
fn a_failed_save_says_so_in_the_interface_language() {
    crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tCouldn't save {name}: {error}\t{name} konnte nicht gespeichert werden: {error}\n");
    let (mut h, _) = host_app(true);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.run_steps(1);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    app.save();
    let shown = app.shown_status();
    let english = app.status.as_ref().map(|(m, _)| m.clone());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(shown.as_deref(), Some("deck.pptx konnte nicht gespeichert werden: the page is gone"));
    assert_eq!(english.as_deref(), Some("Couldn't save deck.pptx: the page is gone"));
}

/// Saves from File > Save As with the Save button, the page in German and the first files failing
/// at once, then gives the oldest files still open the `later` answers, and returns the status as
/// shown and in English.
fn fail_from_the_save_as_page<const N: usize>(
    files: ScriptedFiles,
    slides: usize,
    file_type: Option<&str>,
    later: [Picked; N],
) -> (Option<String>, Option<String>) {
    // Only the template is translated, so an English reason set as plain text stays English.
    crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tCouldn't save {name}: {error}\t{name} konnte nicht gespeichert werden: {error}\n");
    let (mut h, got) = host_app_with(files);
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().open_from_host(Some("deck.pptx"), &pptx(slides));
    // Opening finishes on a later frame and closes the File view.
    h.run_steps(3);
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    let page = |h: &egui_kittest::Harness<'static, SlideApp>, label: &str| {
        let group = h.get_by_role_and_label(egui::accesskit::Role::Group, "File view");
        // The navigation's own Save comes first; the page's button is the last one.
        group.query_all_by_role_and_label(egui::accesskit::Role::Button, label).last().expect("the page's button").click();
    };
    if let Some(file_type) = file_type {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Save as type").click();
        h.run_steps(3);
        h.get_by_label(file_type).click();
        h.run_steps(3);
    }
    page(&h, "Save");
    h.run_steps(3);
    assert_eq!(got.requests().len(), slides, "one save per file");
    for picked in later {
        let ticket = h.state().pending_files.first().expect("a file still open").ticket;
        assert!(got.answer_to(ticket, picked));
        h.state_mut().take_file_answers();
        h.run_steps(3);
    }
    let app = h.state_mut();
    assert!(app.backstage.is_some(), "a failed save leaves the File view open");
    let shown = app.shown_status();
    let english = app.status.as_ref().map(|(m, _)| m.clone());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    (shown, english)
}

/// File > Save As keeps the failed save's message in the interface language: it set the English
/// reason over it, as the page's save can fail before the button's click is handled (#2111).
#[test]
fn a_save_that_fails_from_the_save_as_page_says_so_in_the_interface_language() {
    let files = ScriptedFiles::answering([Picked::Failed("the page is gone".into())]).in_browser().hosted();
    let (shown, english) = fail_from_the_save_as_page(files, 1, None, []);
    let (shown, english) = (shown.unwrap(), english.unwrap());
    assert!(shown.ends_with(" konnte nicht gespeichert werden: the page is gone"), "{shown}");
    assert!(english.starts_with("Couldn't save ") && english.ends_with(": the page is gone"), "{english}");
}

/// With a file per slide the first failure is the one reported, in the interface language too.
#[test]
fn the_first_of_several_failed_files_is_reported_in_the_interface_language() {
    let files = ScriptedFiles::answering([Picked::Failed("first".into()), Picked::Failed("second".into())]).in_browser().hosted();
    let (shown, english) = fail_from_the_save_as_page(files, 2, Some("PNG Pictures, all slides (*.png)"), []);
    let (shown, english) = (shown.unwrap(), english.unwrap());
    assert!(shown.ends_with(" konnte nicht gespeichert werden: first"), "{shown}");
    assert!(english.starts_with("Couldn't save ") && english.ends_with(": first"), "{english}");
}

/// A later file that downloads or is cancelled doesn't replace the first failure, whether that
/// came at once or was delayed, also while other files are still open (#2111).
#[test]
fn a_later_download_does_not_hide_the_first_failed_file() {
    let failed = || Picked::Failed("first".into());
    let downloaded = || Picked::Downloaded("second.png".into());
    let png = Some("PNG Pictures, all slides (*.png)");
    let check = |(shown, english): (Option<String>, Option<String>)| {
        let (shown, english) = (shown.unwrap(), english.unwrap());
        assert!(shown.ends_with(" konnte nicht gespeichert werden: first"), "{shown}");
        assert!(english.starts_with("Couldn't save ") && english.ends_with(": first"), "{english}");
    };
    let files = ScriptedFiles::held().in_browser().hosted();
    files.queue(failed());
    check(fail_from_the_save_as_page(files, 2, png, [downloaded()]));
    let files = ScriptedFiles::held().in_browser().hosted();
    check(fail_from_the_save_as_page(files, 2, png, [failed(), downloaded()]));
    for later in [[failed(), Picked::Cancelled], [Picked::Cancelled, failed()]] {
        let files = ScriptedFiles::held().in_browser().hosted();
        check(fail_from_the_save_as_page(files, 2, png, later));
    }
    // The third file has not answered yet.
    let files = ScriptedFiles::held().in_browser().hosted();
    check(fail_from_the_save_as_page(files, 3, png, [failed(), downloaded()]));
}

/// Only an untouched start presentation gives way: one with changes stays open beside the file.
#[test]
fn an_edited_start_presentation_stays_open() {
    let (mut h, _) = host_app(false);
    let app = h.state_mut();
    edit(app);
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(path(app).as_deref(), Some("deck.pptx"));
}

/// Only the first file from the page takes the start presentation's place. The bug this
/// prevents: a file sent without a name opens untitled and unchanged, as the start presentation
/// is, so the page's next file closed it.
#[test]
fn only_the_first_file_from_the_page_replaces_the_start_presentation() {
    let (mut h, _) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(None, &pptx(2));
    app.open_from_host(Some("deck.pptx"), &pptx(3));
    let slides: Vec<usize> = app.session.documents().iter().map(|d| d.doc.slides.len()).collect();
    assert_eq!(slides, [2, 3], "the file sent without a name stays open beside the next one");
    assert_eq!(path(app).as_deref(), Some("deck.pptx"));
}

/// The command palette runs `file.save` by id. With a file of its own the engine would write to
/// that path, which a browser can't; in host mode it goes to the page like Ctrl+S.
#[test]
fn palette_save_goes_to_the_page() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    let r = app.run("file.save", json!({})).unwrap();
    assert_eq!(r["path"], "deck.pptx");
    assert_eq!(calls(&got), [("deck.pptx".to_string(), false)]);
    assert!(!app.session.active().unwrap().is_dirty());
}

#[test]
fn hosted_pathless_save_validates_the_requested_format_before_sending_bytes() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    let snapshot = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    for format in ["txt", "pdf", "gif", "outline", "deckcraft"] {
        let error = app.run("file.save", json!({"format": format})).unwrap_err();
        assert!(error.contains(if format == "deckcraft" { "does not match" } else { "Export" }), "{format}: {error}");
        assert!(calls(&got).is_empty(), "invalid Save must not hand a file to the page");
        assert!(Arc::ptr_eq(&app.session.doc().unwrap().doc, &snapshot));
        assert!(app.session.doc().unwrap().is_dirty());
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
        assert_eq!(path(app).as_deref(), Some("deck.pptx"));
    }
    app.run("file.save", json!({"format": "pptx"})).unwrap();
    assert_eq!(calls(&got), [("deck.pptx".to_string(), false)]);
    assert!(!app.session.doc().unwrap().is_dirty());
}

/// The bug this prevents: `file.save` by id reported the file's name as saved when the page refused it, so an
/// automation client could not tell the presentation still had unsaved changes.
#[test]
fn palette_save_the_page_refuses_is_an_error() {
    let (mut h, _) = host_app(true);
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    assert!(app.run("file.save", json!({})).is_err());
    assert!(app.session.active().unwrap().is_dirty());
}

/// A file the page sent without a name, or with a name that isn't a presentation's, has no file
/// of its own: Save is a new `.deckcraft`, never an overwrite of an invented `Presentation.pptx`.
#[test]
fn a_file_sent_without_a_presentation_name_saves_as_a_new_file() {
    for (name, saved) in [(None, "Presentation.deckcraft"), (Some("Talk"), "Talk.deckcraft")] {
        let (mut h, got) = host_app(false);
        let app = h.state_mut();
        app.open_from_host(name, &pptx(2));
        assert_eq!(app.session.documents().len(), 1, "{name:?}");
        assert_eq!(app.session.active().unwrap().doc.slides.len(), 2, "{name:?}");
        assert_eq!(path(app), None, "{name:?}");
        app.save();
        assert_eq!(calls(&got), [(saved.to_string(), true)], "{name:?}");
    }
}

/// An outline from the page opens as a new untitled presentation, as File › Open does on the
/// desktop: the blank start presentation gives way, and Save is a new file.
#[test]
fn an_outline_from_the_page_opens_as_a_new_presentation() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("notes.md"), b"# One\n\n# Two\n\n# Three\n");
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.session.active().unwrap().doc.slides.len(), 3);
    assert_eq!(path(app), None);
    app.save();
    assert_eq!(calls(&got), [("notes.deckcraft".to_string(), true)]);
}

/// A damaged file from the page opens as an untitled "(Repaired)" copy, so Save is a new file
/// and can't overwrite the page's original with the emptied media.
#[test]
fn a_damaged_file_from_the_page_saves_as_a_new_repaired_file() {
    let mut p = deckcraft_model::Presentation::default();
    p.add_media("a.png", "image/png", b"PICTURE-BYTES-0123456789".to_vec());
    let mut bad = deckcraft_engine::cmd::file::save_bytes(&p, "deckcraft").unwrap();
    // Pictures are stored as they are, so flipping a byte breaks the entry's CRC.
    let at = bad.windows(13).position(|w| w == b"PICTURE-BYTES").unwrap();
    bad[at] ^= 0xff;
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("talk.deckcraft"), &bad);
    assert_eq!(path(app), None);
    assert!(app.session.active().unwrap().title().ends_with("(Repaired)"));
    app.save();
    assert_eq!(calls(&got), [("talk (Repaired).deckcraft".to_string(), true)]);
}

/// #1898: a read-only hosted session hands the page nothing — not a save, not a Save As, and not
/// the "copies" either (Export › PDF, Print go through the host's `download`, which is a
/// `deckcraft:save` on the page's side). Viewing still works and the deck stays clean.
#[test]
fn a_read_only_host_session_sends_the_page_nothing() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.open_from_host(Some("Lecture 3.pptx"), &pptx(2));
    app.session.read_only = true;
    app.save();
    app.save_as_dialog("deckcraft");
    assert!(app.run("file.saveTemplate", serde_json::json!({})).unwrap_err().contains("read-only"), "template save is refused before path handling");
    assert!(!app.export_as("pdf", serde_json::json!({})), "Export refuses");
    assert!(!app.export_as("pngAll", serde_json::json!({})), "Export All Images refuses");
    assert!(!app.print_pdf(serde_json::json!({})), "Print refuses");
    assert!(got.requests().is_empty(), "nothing was posted to the page: {:?}", calls(&got));
    assert!(app.status.as_ref().is_some_and(|s| s.0.contains("read-only")), "{:?}", app.status);
    assert!(!app.session.active().unwrap().is_dirty());
    app.run("slide.next", serde_json::json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.slide, 1, "navigation still works");
}

#[test]
fn hosted_read_only_exports_refuse_before_selecting_an_output() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    app.session.read_only = true;
    for format in ["pdf", "pngAll", "outline"] {
        assert!(!app.export_as(format, serde_json::json!({})));
        assert!(app.status.as_ref().is_some_and(|s| s.0 == deckcraft_engine::READ_ONLY_REFUSED));
    }
    assert!(!app.print_pdf(serde_json::json!({})));
    assert!(got.requests().is_empty(), "refuse before requesting an output path");
}

#[test]
fn read_only_ribbon_disables_mutations_but_keeps_navigation() {
    let (mut h, _) = host_app(false);
    let app = h.state_mut();
    assert!(deckcraft_engine::find_command("slide.new").unwrap().info(&app.session).enabled);
    app.session.read_only = true;
    for id in ["slide.new", "edit.undo", "file.save", "file.saveAs"] {
        assert!(!deckcraft_engine::find_command(id).unwrap().info(&app.session).enabled, "{id}");
    }
    for id in ["slide.next", "slide.inspect", "edit.selectAll"] {
        assert!(deckcraft_engine::find_command(id).unwrap().info(&app.session).enabled, "{id}");
    }
}

#[test]
fn read_only_quick_access_and_rehearsal_refuse_but_viewing_stays_available() {
    let (mut h, got) = host_app(false);
    let app = h.state_mut();
    // The fixture creates its hosted placeholder before the first frame reconciles the start
    // screen. Test document-mode Quick Access, not the File view's separate command policy.
    app.run("app.home", json!({"on": false})).unwrap();
    assert!(!app.backstage_open());
    edit(app);
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert!(crate::ribbon::qat::is_enabled(app, "edit.redo"));
    app.session.execute("edit.redo", &json!({})).unwrap();
    assert!(crate::ribbon::qat::is_enabled(app, "edit.undo"));
    app.session.read_only = true;
    let document = app.session.active().unwrap().doc.clone();
    for id in ["file.save", "edit.undo", "edit.redo"] {
        assert!(!crate::ribbon::qat::is_enabled(app, id), "{id}");
    }
    let indices: Vec<_> = app
        .ui
        .qat
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item.id.as_str(), "file.save" | "edit.undo" | "edit.redo"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(indices.len(), 3);
    for index in indices {
        assert!(!crate::ribbon::qat::run_index(app, index), "disabled keyboard entry does not run");
    }
    let uid = app.session.active().unwrap().uid;
    assert!(matches!(app.save_as_outcome_for(uid, "pptx", "copy.pptx", None), crate::app::files::SaveOutcome::Failed(_)));
    assert!(got.requests().is_empty());
    assert!(app.run("show.start", json!({"rehearse": true})).unwrap_err().contains(deckcraft_engine::READ_ONLY_REFUSED));
    assert!(app.show.is_none(), "refuse rehearsal before starting a show");
    app.run("show.start", json!({})).unwrap();
    assert!(app.show.as_ref().is_some_and(|show| !show.rehearse));
    assert_eq!(app.session.active().unwrap().doc, document);
    app.session.read_only = false;
    app.run("show.start", json!({"rehearse": true})).unwrap();
    assert!(app.show.as_ref().is_some_and(|show| show.rehearse), "writable rehearsal remains available");
}

#[test]
fn read_only_does_not_record_a_pending_save_acknowledgement() {
    let (mut h, files) = host_app_with(ScriptedFiles::held().in_browser().hosted());
    let app = h.state_mut();
    app.open_from_host(Some("deck.pptx"), &pptx(1));
    edit(app);
    let baseline = app.session.active().unwrap().saved_doc.clone();
    app.save();
    let ticket = app.pending_files.last().unwrap().ticket;
    app.session.read_only = true;
    files.answer_to(ticket, Picked::Saved { path: "deck.pptx".into(), file_type: None });
    app.take_file_answers();
    assert!(Arc::ptr_eq(&app.session.active().unwrap().saved_doc, &baseline));
    assert!(app.session.active().unwrap().is_dirty());
}

#[test]
fn read_only_unhosted_outline_copy_can_finish_without_recording_a_save() {
    let (mut h, files) = host_app_with(ScriptedFiles::held());
    let app = h.state_mut();
    app.open_from_host(Some("notes.md"), b"# One\n\n# Two\n");
    edit(app);
    let baseline = app.session.active().unwrap().saved_doc.clone();
    let document = app.session.active().unwrap().doc.clone();
    let original_path = path(app);
    app.session.read_only = true;
    assert!(!app.export_as("outline", json!({})), "the copy waits for its destination");
    let ticket = app.pending_files.last().unwrap().ticket;
    let output = Path::new("read-only-copy.md");
    files.answer_to(ticket, Picked::Saved { path: output.into(), file_type: None });
    app.take_file_answers();
    let bytes = files.file(output).expect("an unhosted outline copy remains permitted");
    assert!(!bytes.is_empty());
    assert!(!bytes.windows(2).any(|pair| pair == b"\r\n"), "a non-txt outline destination keeps LF");
    assert_eq!(app.session.active().unwrap().doc, document);
    assert!(Arc::ptr_eq(&app.session.active().unwrap().saved_doc, &baseline));
    assert!(app.session.active().unwrap().is_dirty());
    assert_eq!(path(app), original_path);
}

/// A late acknowledgement records the bytes sent, preserving edits made while it was pending.
#[test]
fn a_delayed_save_records_its_snapshot_and_keeps_later_edits_dirty() {
    let (mut h, files) = host_app_with(ScriptedFiles::held().in_browser().hosted());
    let app = h.state_mut();
    let name = "deck.pptx";
    app.open_from_host(Some(name), &pptx(1));
    app.session.execute("slide.new", &json!({})).unwrap();
    let uid = app.session.active().unwrap().uid;
    let serialized = app.session.active().unwrap().doc.clone();
    app.save();
    let ticket = app.pending_files.last().unwrap().ticket;
    app.session.execute("slide.new", &json!({})).unwrap();
    let edited = app.session.active().unwrap().doc.clone();
    app.session.execute("file.new", &json!({})).unwrap();
    let viewing = app.session.active().unwrap().uid;
    files.answer_to(ticket, Picked::Saved { path: name.into(), file_type: None });
    app.take_file_answers();
    app.take_file_answers();
    assert_eq!(app.session.active().unwrap().uid, viewing);
    let original = app.session.documents().iter().find(|d| d.uid == uid).unwrap();
    assert!(original.is_dirty());
    assert!(Arc::ptr_eq(&original.doc, &edited));
    assert!(Arc::ptr_eq(&original.saved_doc, &serialized));
    let written = files.file(Path::new(name)).unwrap();
    let reopened = deckcraft_engine::cmd::file::loaded_file(name, &written).unwrap();
    assert_eq!(reopened.doc.slides.len(), serialized.slides.len());
    assert!(reopened.doc.slides.len() < original.doc.slides.len());
    let index = app.session.documents().iter().position(|d| d.uid == uid).unwrap();
    app.session.set_active(index);
    app.save();
    let ticket = app.pending_files.last().unwrap().ticket;
    files.answer_to(ticket, Picked::Saved { path: name.into(), file_type: None });
    app.take_file_answers();
    assert!(!app.session.active().unwrap().is_dirty());
    let written = files.file(Path::new(name)).unwrap();
    let reopened = deckcraft_engine::cmd::file::loaded_file(name, &written).unwrap();
    assert_eq!(reopened.doc.slides.len(), edited.slides.len());
}

/// A native save failure remains actionable across a cancelled Save As and clears only after success.
#[test]
fn failed_native_save_can_retry_the_original_document_after_focus_changes() {
    let original_bytes = pptx(1);
    let files = Arc::new(
        ScriptedFiles::answering([Picked::Cancelled, Picked::Saved { path: "Recovered.pptx".into(), file_type: None }])
            .failing_writes("Original.pptx")
            .with_file("Original.pptx", original_bytes.clone()),
    );
    let (mut h, got) = host_app_with_files(files.clone());
    let app = h.state_mut();
    app.open_from_host(Some("Original.pptx"), &original_bytes);
    let original = app.session.active().unwrap().uid;
    edit(app);
    app.save();
    assert!(app.session.active().unwrap().is_dirty());
    assert!(app.dialogs.save_failures.contains_key(&original));
    assert_eq!(
        app.dialogs.save_failures[&original],
        format!("Couldn't save Original.pptx: {}", craft::host::FileError::PermissionDenied("Original.pptx".into()))
    );
    assert!(files.written().is_empty());
    assert_eq!(files.file(std::path::Path::new("Original.pptx")), Some(original_bytes.clone()));
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "The file was not saved")
        .get_by_role_and_label(egui::accesskit::Role::Button, "Save As…")
        .click();
    h.run_steps(2);
    assert!(h.state().dialogs.save_failures.contains_key(&original), "cancelling Save As retains the failure");
    assert_eq!(files.file(std::path::Path::new("Original.pptx")), Some(original_bytes.clone()));
    assert!(h.state().session.documents().iter().find(|doc| doc.uid == original).unwrap().is_dirty());

    let app = h.state_mut();
    app.session.execute("file.new", &json!({})).unwrap();
    let other = app.session.active().unwrap().uid;
    let target = app.session.documents().iter().find(|doc| doc.uid == original).unwrap();
    let (name, format, _) = crate::app::files::save_target(target);
    assert_eq!(format, "pptx");
    assert_eq!(name, "Original.pptx");
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "The file was not saved")
        .get_by_role_and_label(egui::accesskit::Role::Button, "Save As…")
        .click();
    h.run_steps(2);
    let app = h.state();
    assert!(!app.dialogs.save_failures.contains_key(&original));
    assert_eq!(app.session.active().unwrap().uid, other);
    let doc = app.session.documents().iter().find(|doc| doc.uid == original).unwrap();
    assert_eq!(doc.path.as_deref(), Some("Recovered.pptx"));
    assert!(!doc.is_dirty());
    assert_eq!(calls(&got), [("Original.pptx".to_string(), true), ("Original.pptx".to_string(), true)]);
    assert_eq!(files.file(std::path::Path::new("Original.pptx")), Some(original_bytes));
    assert!(files.written().contains(&std::path::PathBuf::from("Recovered.pptx")));
    let recovered = files.file(std::path::Path::new("Recovered.pptx")).unwrap();
    assert!(deckcraft_engine::cmd::file::loaded_file("Recovered.pptx", &recovered).is_ok());
}

/// Escape answers the prompt's Cancel-role Close choice, dismissing only the warning.
#[test]
fn escape_dismisses_save_failure_warning_without_saving_or_discarding() {
    let original_bytes = pptx(1);
    let files = Arc::new(ScriptedFiles::new().failing_writes("Original.pptx").with_file("Original.pptx", original_bytes.clone()));
    let (mut h, got) = host_app_with_files(files.clone());
    let app = h.state_mut();
    app.open_from_host(Some("Original.pptx"), &original_bytes);
    let uid = app.session.active().unwrap().uid;
    edit(app);
    app.save();
    h.run_steps(2);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "The file was not saved").is_some());

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().dialogs.save_failures.contains_key(&uid));
    assert!(crate::dialogs::top_dialog(&h.ctx).is_none());
    assert!(h.state().session.documents().iter().find(|doc| doc.uid == uid).unwrap().is_dirty());
    assert_eq!(files.file(std::path::Path::new("Original.pptx")), Some(original_bytes.clone()));
    assert!(calls(&got).is_empty(), "Escape must not invoke Save As");

    h.run_steps(2);
    assert!(!h.state().dialogs.save_failures.contains_key(&uid));
    assert!(crate::dialogs::top_dialog(&h.ctx).is_none());
}
