//! File-page policies exercised through the app's installed host and real UI input.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft::host::{FileError, PickKind, Picked, ScriptedFiles};
use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, Node};
use serde_json::json;

use crate::backstage::{Backstage, Page, PrintScope, SAVE_TYPES, print_page_size, print_params, print_slides};
use crate::{Services, SlideApp};

fn harness(session: Session, files: Arc<ScriptedFiles>) -> Harness<'static, SlideApp> {
    let mut h = crate::test_harness::harness_with(
        session,
        Services::default(),
        Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0),
        |platform| platform.host = platform.host.with_files(files),
    );
    h.run_steps(3);
    h
}

fn new_app() -> Harness<'static, SlideApp> {
    harness(Session::with_new(), Arc::new(ScriptedFiles::new()))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("deckcraft-backstage-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn navigation<'a>(h: &'a Harness<'_, SlideApp>) -> Node<'a> {
    h.get_by_role_and_label(Role::Group, "File view").get_by_role_and_label(Role::Group, "File navigation")
}

fn in_navigation(node: &Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(node) = parent {
        let access = node.accesskit_node();
        if access.role() == Role::Group && access.label().as_deref() == Some("File navigation") {
            return true;
        }
        parent = node.parent();
    }
    false
}

fn page_button<'a>(h: &'a Harness<'_, SlideApp>, label: &'a str) -> Node<'a> {
    h.get_by_role_and_label(Role::Group, "File view")
        .query_all_by_role_and_label(Role::Button, label)
        .find(|node| !in_navigation(node))
        .unwrap_or_else(|| panic!("no page button {label}"))
}

fn page_choice<'a>(h: &'a Harness<'_, SlideApp>, label: &'a str) -> Node<'a> {
    h.get_by_role_and_label(Role::Group, "File view")
        .query_all_by_label_contains(label)
        .find(|node| !in_navigation(node))
        .unwrap_or_else(|| panic!("no page choice {label}"))
}

fn select_option(h: &mut Harness<'_, SlideApp>, field: &str, option: &str) {
    h.get_by_role_and_label(Role::Group, "File view").get_by_role_and_label(Role::ComboBox, field).click();
    h.run_steps(2);
    // The select's options are in its popup, outside the page's accessibility group.
    h.get_by_role_and_label(Role::ListBoxOption, option).click();
    h.run_steps(2);
}

fn page(h: &Harness<'_, SlideApp>) -> Option<Page> {
    h.state().backstage.as_ref().map(|backstage| backstage.page)
}

fn saved_path(files: &ScriptedFiles, extension: &str) -> PathBuf {
    let request = files
        .requests()
        .into_iter()
        .find(|request| request.file_name.as_deref().is_some_and(|name| Path::new(name).extension().is_some_and(|ext| ext == extension)))
        .expect("the requested format was saved");
    request.directory.unwrap_or_default().join(request.file_name.unwrap())
}

/// Whether the closing guard's unsaved-changes question is open; the typed prompt carries no command key.
fn close_prompt_open(h: &Harness<'_, SlideApp>) -> bool {
    craft::ui::shell::WindowDialogs::of(&h.ctx, &craft::ui::runtime::env::WindowKey::main())
        .with(|host| host.get::<craft::ui::dialog::UnsavedChangesDialog>().is_some())
}

/// Wait until `done` — the caller's terminal state — holds. The picker and
/// the read both run off the UI thread, and a fast open can start and finish
/// between frames, so `opening` being `Some` may never be observed; only the
/// outcome the caller expects proves the attempt landed. Fails loudly on
/// timeout instead of letting the caller's assertions race a slow machine.
fn wait_for_open(h: &mut Harness<'_, SlideApp>, what: &str, done: impl Fn(&Harness<'_, SlideApp>) -> bool) {
    for _ in 0..500 {
        h.run_steps(1);
        if done(h) {
            h.run_steps(3);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn every_page_renders() {
    let mut h = new_app();
    let checks = [
        (Page::Home, "Recent"),
        (Page::New, "Search for themes and templates"),
        (Page::Open, "Browse"),
        (Page::Info, "Hidden slides"),
        (Page::SaveAs, "Not saved yet"),
        (Page::Print, "Print Hidden Slides"),
        (Page::Export, "Create PDF Document"),
        (Page::About, "Credits"),
    ];
    for (shown, marker) in checks {
        h.state_mut().run("app.backstage", json!({"page": shown.id()})).unwrap();
        h.run_steps(3);
        assert_eq!(page(&h), Some(shown));
        let view = h.get_by_role_and_label(Role::Group, "File view");
        assert!(view.query_all_by_label_contains(marker).any(|node| !in_navigation(&node)), "{} has its own content", shown.label());
        navigation(&h).get_by_role_and_label(Role::Button, shown.label());
    }
}

#[test]
fn the_embedded_about_page_hides_only_the_community_link() {
    for hidden in [false, true] {
        let mut h = new_app();
        if hidden {
            h.state_mut().hide_about_community_link();
        }
        h.state_mut().run("app.backstage", json!({"page": Page::About.id()})).unwrap();
        h.run_steps(3);
        let view = h.get_by_role_and_label(Role::Group, "File view");
        assert_eq!(view.query_by_label("Join our community on Discord").is_none(), hidden);
        assert!(view.query_by_label("Source on GitHub").is_some());
    }
}

/// The New page heads its starter templates as production did, with a plain heading: nothing folds them away.
#[test]
fn the_new_pages_templates_have_no_fold() {
    let mut h = new_app();
    h.state_mut().run("app.backstage", json!({"page": Page::New.id()})).unwrap();
    h.run_steps(3);
    let view = h.get_by_role_and_label(Role::Group, "File view");
    assert!(view.query_all_by_label("Templates").next().is_some(), "the templates have their heading");
    assert!(
        view.query_all_by_label("Templates").all(|node| node.accesskit_node().data().is_expanded().is_none()),
        "the templates heading opens and closes nothing"
    );
    page_choice(&h, "Briefing");
}

/// Home heads its new presentations and starter templates with plain page headings, as the New page does: neither
/// folds away, and each keeps its link to the New page.
#[test]
fn the_home_pages_headings_have_no_fold() {
    let mut h = new_app();
    h.state_mut().run("app.backstage", json!({"page": Page::Home.id()})).unwrap();
    h.run_steps(3);
    let view = h.get_by_role_and_label(Role::Group, "File view");
    for heading in ["New", "Templates"] {
        let mut nodes = view.query_all_by_label(heading).filter(|node| !in_navigation(node)).peekable();
        assert!(nodes.peek().is_some(), "Home has its {heading} heading");
        assert!(nodes.all(|node| node.accesskit_node().data().is_expanded().is_none()), "the {heading} heading opens and closes nothing");
    }
    page_choice(&h, "More themes");
    page_choice(&h, "More templates");
}

#[test]
fn open_lists_recent_files_and_opens_one() {
    let dir = temp_dir("open");
    let path = dir.join("Quarterly review.pptx").to_string_lossy().to_string();
    let mut session = Session::with_new();
    session.execute("file.saveAs", &json!({"path": path})).unwrap();
    let files = Arc::new(ScriptedFiles::new().with_file(&path, std::fs::read(&path).unwrap()));
    let mut h = harness(Session::with_new(), files);
    h.state_mut().ui.recent = vec![path.clone(), dir.join("Other.pptx").to_string_lossy().to_string()];
    h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
    h.run_steps(3);
    // The row and its remove button both name the file.
    assert!(h.query_all_by_label_contains("Other.pptx").next().is_some());
    h.get_by_role_and_label(Role::TextInput, "Search for a file").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Search for a file").type_text("quarter");
    h.run_steps(2);
    assert!(h.query_all_by_label_contains("Other.pptx").next().is_none(), "the search filters by file name");
    page_choice(&h, "Quarterly review.pptx").click();
    wait_for_open(&mut h, "the recent file to open", |h| {
        h.state().session.documents().len() == 2
            && h.state().session.active().is_some_and(|doc| doc.path.as_deref() == Some(path.as_str()))
            && h.state().backstage.is_none()
    });
    assert_eq!(h.state().session.documents().len(), 2);
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(path.as_str()));
    assert!(h.state().backstage.is_none());
    assert_eq!(h.state().ui.recent.first(), Some(&path));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #2661: choosing the already-active presentation from Recent on the rendered Home page
/// brings it forward: the File view closes (it is not restored by the page's close handling)
/// even though neither the document count nor the active document changed.
#[test]
fn recent_row_for_the_active_presentation_closes_the_file_view() {
    let dir = temp_dir("recent-active");
    let path = dir.join("Quarterly review.pptx").to_string_lossy().to_string();
    let mut session = Session::with_new();
    session.execute("file.saveAs", &json!({"path": path})).unwrap();
    let files = Arc::new(ScriptedFiles::new().with_file(&path, std::fs::read(&path).unwrap()));
    let mut h = harness(session, files);
    h.state_mut().ui.recent = vec![path.clone()];
    h.state_mut().run("app.backstage", json!({"page": "home"})).unwrap();
    h.run_steps(3);
    assert!(h.state().backstage_open());
    page_choice(&h, "Quarterly review.pptx").click();
    h.run_steps(3);
    assert!(!h.state().backstage_open(), "the active presentation comes forward out of the File view");
    assert_eq!(h.state().session.documents().len(), 1, "no second copy");
    assert!(h.state().fresh_status().is_some_and(|m| m.ends_with("is already open")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A recent row's remove button and the automation command drop only that file, and the command refuses a path that
/// is not in the list instead of reporting success.
#[test]
fn a_recent_row_removes_its_file_through_the_command() {
    let mut h = new_app();
    let (kept, removed) = ("/decks/kept.pptx".to_string(), "/decks/removed.pptx".to_string());
    h.state_mut().ui.recent = vec![kept.clone(), removed.clone()];
    h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Remove removed.pptx from Recent").click();
    h.run_steps(3);
    assert_eq!(h.state().ui.recent, vec![kept.clone()], "the clicked row's file left the list");
    assert!(h.query_all_by_label_contains("removed.pptx").next().is_none(), "its row is gone");
    assert!(h.state_mut().run("app.forgetRecent", json!({"path": removed})).is_err(), "a path not in the list is an error");
    let reply = h.state_mut().run("app.forgetRecent", json!({"path": kept})).unwrap();
    assert_eq!(reply["recent"], json!([]));
}

#[test]
fn save_as_and_export_run_the_file_commands() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut h = harness(Session::with_new(), files.clone());
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    navigation(&h).get_by_role_and_label(Role::Button, "Save").click();
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::SaveAs));
    page_button(&h, "Save").click();
    h.run_steps(3);
    let pptx = saved_path(&files, "pptx");
    assert!(files.file(&pptx).is_some());
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), pptx.to_str());
    assert!(h.state().backstage.is_none());

    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    page_button(&h, "Create PDF").click();
    h.run_steps(3);
    assert!(files.file(&saved_path(&files, "pdf")).unwrap().starts_with(b"%PDF"));

    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    page_choice(&h, "Change File Type").click();
    h.run_steps(3);
    page_choice(&h, "Outline (*.txt)").click();
    h.run_steps(2);
    page_button(&h, "Save As").click();
    h.run_steps(3);
    assert!(files.file(&saved_path(&files, "txt")).is_some());
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), pptx.to_str(), "exports leave the document's file alone");

    let picks = files.requests().len();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    navigation(&h).get_by_role_and_label(Role::Button, "Save").click();
    h.run_steps(3);
    assert!(!h.state().session.active().unwrap().is_dirty());
    assert!(h.state().backstage.is_none());
    assert_eq!(files.requests().len(), picks, "saving in place asks for no path");
}

/// #1929: on Windows a name typed over the suggested one comes back without an extension, and
/// the presentation was then written under the bare name. Save As and Export add the chosen one.
#[test]
fn save_as_and_export_add_the_extension_the_dialog_dropped() {
    let dir = temp_dir("saveas-noext");
    let title = Session::with_new().active().unwrap().title();
    let bare = dir.join(&title);
    let files = Arc::new(ScriptedFiles::answering((0..3).map(|_| Picked::Saved { path: bare.clone(), file_type: None })));
    let mut h = harness(Session::with_new(), files);
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    page_button(&h, "Save").click();
    h.run_steps(3);
    let pptx = dir.join(format!("{title}.pptx"));
    assert!(pptx.is_file(), "the .pptx the dialog dropped is added back");
    assert!(!dir.join(&title).exists(), "nothing is written under the bare name");
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(pptx.to_string_lossy().as_ref()));

    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    page_button(&h, "Create PDF").click();
    h.run_steps(3);
    assert!(std::fs::read(dir.join(format!("{title}.pdf"))).unwrap().starts_with(b"%PDF"), "exports get theirs too");

    // The bare name again, now that `<title>.pptx` exists: the dialog only confirmed the bare
    // name, so the existing file is kept and the status bar says why.
    h.state_mut().run("slide.new", json!({})).unwrap();
    let before = std::fs::read(&pptx).unwrap();
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    page_button(&h, "Save").click();
    h.run_steps(3);
    assert_eq!(std::fs::read(&pptx).unwrap(), before, "not overwritten without the dialog's replace prompt");
    assert!(h.state().status.as_ref().is_some_and(|s| s.0.contains("already exists")), "{:?}", h.state().status);
    assert!(h.state().session.active().unwrap().is_dirty(), "a refused write does not mark the document saved");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A harness over a small deck whose one slide carries text, so a PDF export rasterizes it.
fn pdf_harness(files: &Arc<ScriptedFiles>) -> Harness<'static, SlideApp> {
    let mut session = Session::with_new();
    session.execute("design.slideSize", &json!({"w": 144, "h": 72, "scale": "none"})).unwrap();
    session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
    session.execute("insert.textBox", &json!({"rect": [12, 12, 100, 22], "text": "Small text"})).unwrap();
    harness(session, files.clone())
}

fn tick_smaller_pdf(h: &mut Harness<'_, SlideApp>) {
    h.get_by_role_and_label(Role::Group, "File view").get_by_role_and_label(Role::CheckBox, "Smaller PDF (150 DPI)").click();
    h.run_steps(2);
}

fn saved_pdf_width(files: &ScriptedFiles) -> u32 {
    let bytes = files.file(&saved_path(files, "pdf")).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
    crate::test_harness::widest_pdf_image(&bytes).expect("the page is rasterized")
}

/// The 150 DPI raster is narrower than the 200 DPI default, in the ratio of the two resolutions.
fn assert_smaller_raster(default: u32, smaller: u32) {
    assert!(smaller < default, "the selected resolution is lower than the default");
    assert_eq!(smaller * 4, default * 3, "150 DPI is three quarters of the default 200 DPI");
}

#[test]
fn backstage_save_as_pdf_uses_the_selected_resolution() {
    let mut widths = Vec::new();
    for smaller in [false, true] {
        let files = Arc::new(ScriptedFiles::new().saving_suggested());
        let mut h = pdf_harness(&files);
        h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Smaller PDF").is_none(), "the option is hidden for presentations");
        select_option(&mut h, "Save as type", "PDF (*.pdf)");
        if smaller {
            tick_smaller_pdf(&mut h);
        }
        page_button(&h, "Save").click();
        h.run_steps(3);
        widths.push(saved_pdf_width(&files));
        assert!(h.state().session.active().unwrap().path.is_none(), "export keeps the presentation's file association");
    }
    assert_smaller_raster(widths[0], widths[1]);
}

#[test]
fn backstage_handouts_use_the_selected_pdf_resolution() {
    let mut widths = Vec::new();
    for smaller in [false, true] {
        let files = Arc::new(ScriptedFiles::new().saving_suggested());
        let mut h = pdf_harness(&files);
        h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
        h.run_steps(3);
        page_choice(&h, "Create Handouts").click();
        h.run_steps(3);
        if smaller {
            tick_smaller_pdf(&mut h);
        }
        page_button(&h, "Create Handouts").click();
        h.run_steps(3);
        widths.push(saved_pdf_width(&files));
    }
    assert_smaller_raster(widths[0], widths[1]);
}

/// The bug this prevents: Save of an opened .pptm (Open XML bytes, so it keeps its path) wrote
/// native DeckCraft bytes over it in place.
#[test]
fn save_of_an_opened_pptm_asks_for_a_new_file_and_leaves_it_alone() {
    let original = deckcraft_engine::cmd::file::save_bytes(&Session::with_new().doc().unwrap().doc, "pptx").unwrap();
    let pptm = Path::new("deck.pptm");
    let files = Arc::new(ScriptedFiles::new().saving_suggested().with_file(pptm, original.clone()));
    let mut h = harness(Session::new(), files.clone());
    h.state_mut().open_path("deck.pptm").unwrap();
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some("deck.pptm"));
    h.state_mut().run("slide.new", json!({})).unwrap();
    let slides = h.state().session.active().unwrap().doc.slides.len();

    h.state_mut().save();

    assert_eq!(files.file(pptm), Some(original), "the macro-enabled file is never written");
    let requests = files.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind, PickKind::Save);
    assert!(requests[0].save_as);
    let copy = saved_path(&files, "pptx");
    assert_ne!(copy.as_path(), pptm);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), copy.to_str());
    assert!(!doc.is_dirty());
    let mut reopened = Session::new();
    reopened
        .execute("file.openBytes", &json!({"name": "copy.pptx", "data": deckcraft_engine::cmd::base64_encode(&files.file(&copy).unwrap())}))
        .unwrap();
    assert_eq!(reopened.doc().unwrap().doc.slides.len(), slides, "the copy is a PowerPoint file with the edit");
}

#[test]
fn save_of_native_bytes_under_an_unsupported_name_suggests_a_native_copy() {
    use deckcraft_engine::cmd::file::{OpenedFileFormat, loaded_file, save_bytes};

    let original = save_bytes(&Session::with_new().doc().unwrap().doc, "deckcraft").unwrap();
    let dir = temp_dir("save-native-backup");
    let backup_path = dir.join("Cedar.bak");
    let copy_path = dir.join("Cedar.deckcraft");
    let pptx_path = dir.join("Explicit.pptx");
    let backup = backup_path.as_path();
    let copy = copy_path.as_path();
    let pptx = pptx_path.as_path();
    let saved = |path: &Path| Picked::Saved { path: path.to_path_buf(), file_type: None };
    let files = Arc::new(ScriptedFiles::answering([Picked::Cancelled, saved(backup), saved(copy), saved(pptx)]).with_file(backup, original.clone()));
    let mut h = harness(Session::new(), files.clone());
    h.state_mut().open_path(backup.to_str().unwrap()).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    let slides = h.state().session.active().unwrap().doc.slides.len();

    // Cancellation keeps the original association and edits.
    h.state_mut().save();
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), backup.to_str());
    assert!(doc.is_dirty());
    assert!(files.written().is_empty());
    assert_eq!(files.file(backup).as_ref(), Some(&original));

    // Choosing the unsupported backup suffix completes a separate native name, never the backup.
    h.state_mut().save();
    let completed = dir.join("Cedar.bak.deckcraft");
    let completed_bytes = std::fs::read(&completed).unwrap();
    assert_eq!(loaded_file("copy.deckcraft", &completed_bytes).unwrap().format, Some(OpenedFileFormat::DeckCraft));
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), completed.to_str());
    assert!(!h.state().session.active().unwrap().is_dirty());
    assert_eq!(files.file(backup).as_ref(), Some(&original));

    h.state_mut().open_path(backup.to_str().unwrap()).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();

    h.state_mut().save();
    let requests = files.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        requests.iter().all(|r| r.kind == PickKind::Save && r.save_as && r.file_name.as_deref() == copy.file_name().and_then(|name| name.to_str()))
    );
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), copy.to_str());
    assert!(!doc.is_dirty());
    let reopened = loaded_file("Cedar.deckcraft", &files.file(copy).unwrap()).unwrap();
    assert_eq!(reopened.format, Some(OpenedFileFormat::DeckCraft));
    assert_eq!(reopened.doc.slides.len(), slides);

    // An explicit Save As from the original backup still honors the chosen presentation format.
    h.state_mut().open_path(backup.to_str().unwrap()).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().save_as_dialog("pptx");
    let opened_pptx = loaded_file("Explicit.pptx", &files.file(pptx).unwrap()).unwrap();
    assert_eq!(opened_pptx.format, Some(OpenedFileFormat::OpenXml));
    assert_eq!(opened_pptx.doc.slides.len(), slides);
    assert_eq!(files.file(backup), Some(original));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn save_as_completes_an_unwritable_suffix_without_writing_that_type() {
    let dir = temp_dir("saveas-unsupported-suffix");
    let picked = dir.join("other.pptm");
    let completed = dir.join("other.pptm.deckcraft");
    let files = Arc::new(ScriptedFiles::answering([Picked::Saved { path: picked.clone(), file_type: None }]));
    let mut h = harness(Session::with_new(), files.clone());
    h.state_mut().run("slide.new", json!({})).unwrap();

    h.state_mut().save_as_dialog("deckcraft");

    assert!(!picked.exists(), "nothing is written under a type DeckCraft can't write");
    let bytes = std::fs::read(&completed).unwrap();
    assert!(deckcraft_engine::cmd::file::loaded_file("copy.deckcraft", &bytes).is_ok());
    let doc = h.state().session.active().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(doc.path.as_deref(), completed.to_str());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn presentation_save_as_protects_completed_destinations_and_can_export_a_copy() {
    let dir = temp_dir("saveas-completed-collisions");
    for name in ["existing.pdf.deckcraft", "existing.txt.deckcraft"] {
        std::fs::write(dir.join(name), b"existing completed destination").unwrap();
    }
    let answers = [dir.join("existing.pdf"), dir.join("existing.txt"), "copy.pdf".into(), "saved.potx".into()]
        .map(|path| Picked::Saved { path, file_type: None });
    let original_pdf = b"old PDF".to_vec();
    let original_txt = b"old outline".to_vec();
    let files =
        Arc::new(ScriptedFiles::answering(answers).with_file("existing.pdf", original_pdf.clone()).with_file("existing.txt", original_txt.clone()));
    let mut session = Session::with_new();
    session.doc_mut().unwrap().path = Some("original.deckcraft".into());
    let mut h = harness(session, files.clone());
    h.state_mut().run("slide.new", json!({})).unwrap();
    for (name, original) in [("existing.pdf", original_pdf), ("existing.txt", original_txt)] {
        h.state_mut().save_as_dialog("deckcraft");
        assert_eq!(files.file(Path::new(name)), Some(original));
        let doc = h.state().session.active().unwrap();
        assert_eq!(doc.path.as_deref(), Some("original.deckcraft"));
        assert!(doc.is_dirty());
        assert_eq!(std::fs::read(dir.join(format!("{name}.deckcraft"))).unwrap(), b"existing completed destination");
    }
    assert!(files.written().is_empty());

    assert!(h.state_mut().export_as("pdf", json!({"dpi": 36})));
    assert!(files.file(Path::new("copy.pdf")).unwrap().starts_with(b"%PDF"));
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some("original.deckcraft"));
    assert!(doc.is_dirty());

    h.state_mut().save_as_dialog("pptx");
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some("saved.potx"));
    assert!(!doc.is_dirty());
    let bytes = files.file(Path::new("saved.potx")).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.openBytes", &json!({"name": "saved.potx", "data": deckcraft_engine::cmd::base64_encode(&bytes)})).unwrap();
    assert_eq!(reopened.doc().unwrap().doc.slides.len(), doc.doc.slides.len());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_on_close_to_an_outline_keeps_the_dirty_presentation_open() {
    let dir = temp_dir("close-completed-collision");
    let completed = dir.join("discarded.txt.pptx");
    std::fs::write(&completed, b"existing completed destination").unwrap();
    let old_outline = b"old outline".to_vec();
    let files = Arc::new(
        ScriptedFiles::answering([Picked::Saved { path: dir.join("discarded.txt"), file_type: None }]).with_file("previous.txt", old_outline.clone()),
    );
    let mut session = Session::with_new();
    session.doc_mut().unwrap().path = Some("previous.txt".into());
    let mut h = harness(session, files.clone());
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(3);
    assert!(close_prompt_open(&h));
    h.get_by_role(Role::AlertDialog).get_by_role_and_label(Role::Button, "Save").click();
    h.run_steps(4);
    assert!(close_prompt_open(&h));
    assert_eq!(files.file(Path::new("previous.txt")), Some(old_outline));
    assert!(files.file(Path::new("discarded.txt")).is_none());
    assert!(files.written().is_empty());
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some("previous.txt"));
    assert!(doc.is_dirty());
    assert_eq!(std::fs::read(completed).unwrap(), b"existing completed destination");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn change_file_type_exports_all_slides_as_pictures() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut h = harness(Session::with_new(), files.clone());
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    let count = h.state().session.active().unwrap().doc.slides.len();
    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    page_choice(&h, "Change File Type").click();
    h.run_steps(3);
    for (format, label, _) in SAVE_TYPES.into_iter().filter(|entry| entry.0 != "pdf") {
        page_choice(&h, label).click();
        h.run_steps(2);
        assert_eq!(h.query_by_label("Transparent background").is_some(), matches!(format, "png" | "pngAll"));
    }
    let mut jpeg_corner_alpha = None;
    for (label, extension, transparent) in [("JPEG Pictures, all slides (*.jpg)", "jpg", false), ("PNG Pictures, all slides (*.png)", "png", true)] {
        h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
        h.run_steps(3);
        page_choice(&h, "Change File Type").click();
        h.run_steps(3);
        page_choice(&h, label).click();
        h.run_steps(2);
        assert_eq!(h.query_by_label("Transparent background").is_some(), transparent);
        if transparent {
            h.get_by_label("Transparent background").click();
            h.run_steps(2);
        }
        page_button(&h, "Save As").click();
        h.run_steps(3);
        let suggested = saved_path(&files, extension);
        let stem = suggested.file_stem().unwrap().to_str().unwrap();
        // A requested Talk.png expands to Talk1.png, Talk2.png, ... in slide order.
        for number in 1..=count {
            let bytes = files.file(&suggested.with_file_name(format!("{stem}{number}.{extension}"))).expect("every slide has a picture");
            let image = deckcraft_render::decode_image(&bytes).unwrap();
            let corner_alpha = image.get_pixel(0, 0).0[3];
            if transparent {
                assert_eq!(corner_alpha, 0, "the slide background was omitted");
                assert!(corner_alpha < jpeg_corner_alpha.expect("the JPEG export ran first"));
            } else {
                assert!(bytes.starts_with(&[0xff, 0xd8]));
                jpeg_corner_alpha = Some(corner_alpha);
            }
        }
        assert!(files.file(&suggested.with_file_name(format!("{stem}{}.{extension}", count + 1))).is_none());
    }
}

#[test]
fn close_closes_and_asks_about_unsaved_changes() {
    let mut h = new_app();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    navigation(&h).get_by_role_and_label(Role::Button, "Close").click();
    h.run_steps(3);
    assert!(h.state().session.documents().is_empty());
    assert_eq!(page(&h), Some(Page::Home));
    page_choice(&h, "Blank Presentation").click();
    h.run_steps(3);
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    navigation(&h).get_by_role_and_label(Role::Button, "Close").click();
    h.run_steps(3);
    assert!(close_prompt_open(&h));
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 1);
    assert!(h.state().backstage_open());
    navigation(&h).get_by_role_and_label(Role::Button, "Close").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Don't Save").click();
    h.run_steps(3);
    assert!(h.state().session.documents().is_empty());
}

#[test]
fn host_close_prompt_keeps_the_presentation_when_the_save_fails() {
    let reason = "the page is gone";
    for fail in [true, false] {
        let answer = if fail { Picked::Failed(reason.into()) } else { Picked::Saved { path: "deck.pptx".into(), file_type: None } };
        let files = Arc::new(ScriptedFiles::answering([answer]).in_browser().hosted());
        let mut h = harness(Session::with_new(), files);
        h.state_mut().run("slide.new", json!({})).unwrap();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::W);
        h.run_steps(3);
        assert!(close_prompt_open(&h));
        // The window's own Save stays in the tree behind the prompt, hidden and disabled.
        h.get_by_role(Role::AlertDialog).get_by_role_and_label(Role::Button, "Save").click();
        h.run_steps(4);
        if fail {
            assert_eq!(h.state().session.documents().len(), 1);
            assert!(h.state().session.active().unwrap().is_dirty());
            assert!(close_prompt_open(&h));
            assert!(h.get_by_role(Role::AlertDialog).query_all_by_label_contains(reason).next().is_some(), "the prompt says why");
        } else {
            assert!(h.state().session.documents().is_empty());
            assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
        }
    }
}

#[test]
fn host_save_as_under_the_same_name_returns_to_the_slide() {
    let success = || Picked::Saved { path: "deck.pptx".into(), file_type: None };
    for answer in [Picked::Cancelled, Picked::Failed("the page refused the file".into()), success()] {
        let succeeds = matches!(&answer, Picked::Saved { .. });
        let files = Arc::new(ScriptedFiles::held().in_browser().hosted());
        let mut h = harness(Session::new(), files.clone());
        h.state_mut().start_for_host().unwrap();
        let deck = deckcraft_engine::cmd::file::save_bytes(&Session::with_new().doc().unwrap().doc, "pptx").unwrap();
        h.state_mut().open_from_host(Some("deck.pptx"), &deck);
        // The page's file arrives between frames: the start screen gives way before File opens again.
        h.run_steps(1);
        h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
        h.run_steps(3);
        let original = h.state().backstage.as_ref().unwrap().instance.clone();
        page_button(&h, "Save").click();
        h.run_steps(3);
        assert!(h.state().backstage.as_ref().is_some_and(|view| Arc::ptr_eq(&view.instance, &original)), "a held save keeps its page");
        assert_eq!(files.requests().len(), 1, "later passes do not resubmit the save");
        assert!(files.answer(answer).is_some());
        h.run_steps(4);
        assert_eq!(h.state().backstage.is_none(), succeeds);
        if !succeeds {
            assert!(h.state().backstage.as_ref().is_some_and(|view| Arc::ptr_eq(&view.instance, &original)));
        }
    }

    let files = Arc::new(ScriptedFiles::held().in_browser().hosted());
    let mut h = harness(Session::with_new(), files.clone());
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    let original = h.state().backstage.as_ref().unwrap().instance.clone();
    page_button(&h, "Save").click();
    h.run_steps(3);
    navigation(&h).get_by_role_and_label(Role::Button, "Back").click();
    h.run_steps(3);
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    let replacement = h.state().backstage.as_ref().unwrap().instance.clone();
    assert!(!Arc::ptr_eq(&original, &replacement));
    assert!(files.answer(success()).is_some());
    h.run_steps(4);
    assert!(
        h.state().backstage.as_ref().is_some_and(|view| Arc::ptr_eq(&view.instance, &replacement)),
        "an old success cannot close a new File view"
    );
    assert!(h.state().session.active().unwrap().path.is_some(), "the old save still completed");
}

#[test]
fn info_shows_and_edits_the_properties() {
    let mut h = new_app();
    h.state_mut().run("file.properties", json!({"title": "Quarterly", "keywords": "sales"})).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("slide.hide", json!({})).unwrap();
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Title").value().as_deref(), Some("Quarterly"));
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Tags").value().as_deref(), Some("sales"));
    assert!(h.query_all_by_label("Not saved yet").next().is_some());
    h.get_by_role_and_label(Role::TextInput, "Author").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Author").type_text("Ada");
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().doc.props.author, "Ada");
    assert!(h.state().backstage_open());
}

/// File › Info shows the file's location as it is, even when it matches a catalog entry; the
/// interface text around it is still translated (#2236 review).
#[test]
fn info_shows_a_path_literally_and_translates_the_text_around_it() {
    crate::i18n::use_fixture("de", "@id\tlanguage.name\tDeutsch\n\tNotes\tNotizen\n\tNot saved yet\tNoch nicht gespeichert\n");
    let mut h = new_app();
    h.state_mut().session.active_mut().unwrap().path = Some("Notes".into());
    h.state_mut().run("app.language", json!({"language": "de"})).unwrap();
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    assert!(h.query_all_by_label("Notizen").next().is_none(), "the path went through the catalog");
    assert!(h.query_all_by_label("Notes").next().is_some(), "the path is shown as it is");
    h.state_mut().session.active_mut().unwrap().path = None;
    h.run_steps(3);
    assert!(h.query_all_by_label("Noch nicht gespeichert").next().is_some(), "interface text is still looked up");
}

#[test]
fn info_keeps_a_property_draft_when_another_field_is_clicked() {
    let mut h = new_app();
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Author").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Author").type_text("Ada");
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Title").click();
    h.run_steps(4);
    assert_eq!(h.state().session.active().unwrap().doc.props.author, "Ada");
}

#[test]
fn info_saves_a_property_draft_when_save_is_clicked() {
    let dir = temp_dir("info-save");
    let path = dir.join("Draft.pptx");
    let mut session = Session::with_new();
    session.execute("file.saveAs", &json!({"path": path})).unwrap();
    let files = Arc::new(ScriptedFiles::new().with_file(&path, std::fs::read(&path).unwrap()));
    let mut h = harness(session, files.clone());
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Author").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Author").type_text("Ada");
    h.run_steps(2);
    navigation(&h).get_by_role_and_label(Role::Button, "Save").click();
    h.run_steps(3);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.doc.props.author, "Ada");
    assert!(!doc.is_dirty());
    assert_ne!(files.file(&path).unwrap(), std::fs::read(&path).unwrap(), "saving writes the edited document");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_start_screen_is_file_home() {
    let mut h = harness(Session::new(), Arc::new(ScriptedFiles::new()));
    assert_eq!(page(&h), Some(Page::Home));
    assert!(navigation(&h).query_by_role_and_label(Role::Button, "Back").is_none());
    assert!(navigation(&h).query_by_role_and_label(Role::Button, "Info").is_none());
    assert!(!navigation(&h).query_all_by_role(Role::Button).any(|node| node.is_focused()));
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(page(&h), Some(Page::Home));
    assert!(h.state_mut().run("app.backstage", json!({"page": "print"})).is_err());
    h.state_mut().run("app.backstage", json!({"keyboard": true})).unwrap();
    h.run_steps(3);
    assert!(navigation(&h).get_by_role_and_label(Role::Button, Page::Home.label()).is_focused());
    page_choice(&h, "Blank Presentation").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 1);
    assert!(h.state().backstage.is_none());
}

#[test]
fn start_screen_ignores_text_paste_and_ime_while_file_keys_navigate() {
    let mut h = harness(Session::new(), Arc::new(ScriptedFiles::new()));
    h.state_mut().run("app.backstage", json!({"keyboard": true})).unwrap();
    h.run_steps(3);
    h.input_mut().events.extend([
        egui::Event::Text("x".into()),
        egui::Event::Paste("pasted".into()),
        egui::Event::Ime(egui::ImeEvent::Preedit { text: "あ".into(), active_range_chars: None }),
        egui::Event::Ime(egui::ImeEvent::Commit("あ".into())),
    ]);
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert!(h.state().session.documents().is_empty());
    assert!(h.state().status.is_none());
    assert_eq!(page(&h), Some(Page::New));
    assert!(h.output().platform_output.ime.is_none());
}

#[test]
fn start_screen_ignores_document_shortcuts() {
    let offered = [
        ("app.openDialog", Modifiers::COMMAND, Key::O),
        ("app.palette", Modifiers::COMMAND | Modifiers::SHIFT, Key::P),
        ("app.preferences", Modifiers::COMMAND, Key::Comma),
        ("app.backstage", Modifiers::ALT, Key::F),
    ];
    let document = [("file.save", Key::S), ("insert.hyperlink", Key::K), ("edit.find", Key::F), ("file.close", Key::W)];
    for (command, modifiers, key) in offered.into_iter().chain(document.map(|(command, key)| (command, Modifiers::COMMAND, key))) {
        let files = Arc::new(ScriptedFiles::new());
        let mut h = harness(Session::new(), files.clone());
        h.key_press_modifiers(modifiers, key);
        h.run_steps(3);
        match command {
            "app.openDialog" => assert!(files.requests().iter().any(|request| request.kind == PickKind::Open)),
            "app.palette" => assert!(h.state().palette_open),
            "app.preferences" => assert!(crate::dialogs::open_keys(&h.ctx).iter().any(|key| key == "preferences")),
            "app.backstage" => assert!(navigation(&h).get_by_role_and_label(Role::Button, Page::Home.label()).is_focused()),
            _ => {
                assert!(files.requests().is_empty());
                assert!(crate::dialogs::open_keys(&h.ctx).is_empty());
                assert!(!h.state().palette_open);
                assert!(h.state().status.is_none());
                assert_eq!(page(&h), Some(Page::Home));
            }
        }
        assert!(h.state().session.documents().is_empty());
    }
    let mut h = new_app();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(3);
    assert!(close_prompt_open(&h));
}

#[test]
fn a_file_that_cant_be_opened_says_why() {
    let path = PathBuf::from("/missing/Notes.pptx");
    let reason = FileError::NotFound(path.clone()).to_string();
    let files = Arc::new(ScriptedFiles::answering([Picked::Paths(vec![path])]));
    let mut h = harness(Session::new(), files);
    h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
    h.run_steps(2);
    page_choice(&h, "Browse").click();
    wait_for_open(&mut h, "the read-failure notice", |h| {
        h.state().session.documents().is_empty() && h.query_all_by_label_contains(&reason).any(|node| !in_navigation(&node))
    });
    assert!(h.state().session.documents().is_empty());
    // The page stays, with the reason in the window's notice over it.
    assert!(h.query_by_role_and_label(Role::Group, "File view").is_some(), "the File view stays");
    assert!(h.query_all_by_label_contains(&reason).any(|node| !in_navigation(&node)), "the read failure is visible over the page");
}

#[test]
fn print_previews_pages_and_prints_a_pdf() {
    let mut h = new_app();
    for _ in 0..3 {
        h.state_mut().run("slide.new", json!({})).unwrap();
    }
    h.state_mut().run("slide.hide", json!({"index": 1})).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Print));
    let caption = |h: &Harness<'_, SlideApp>| {
        h.get_by_role_and_label(Role::Group, "File view")
            .query_all_by_label_contains("Page ")
            .find_map(|node| node.accesskit_node().label().filter(|label| label.contains(" of ")))
            .expect("the page pager's caption")
    };
    let position = |caption: &str| {
        let numbers: Vec<usize> = caption.split_whitespace().filter_map(|word| word.parse().ok()).collect();
        (numbers[0], numbers[1])
    };
    let slides = position(&caption(&h));
    select_option(&mut h, "Print layout", "Handouts (4 slides per page)");
    let handouts = position(&caption(&h));
    assert!(handouts.1 < slides.1, "handouts have fewer pages");
    select_option(&mut h, "Print layout", "Full Page Slides");
    h.get_by_role_and_label(Role::Group, "File view").get_by_role_and_label(Role::CheckBox, "Print Hidden Slides").click();
    h.run_steps(2);
    let including_hidden = position(&caption(&h));
    assert!(including_hidden.1 > slides.1, "including the hidden slide adds a page");
    h.get_by_role_and_label(Role::Button, "Next").click();
    h.run_steps(2);
    let advanced = position(&caption(&h));
    assert!(advanced.0 > including_hidden.0);
    assert_eq!(advanced.1, including_hidden.1, "advancing preserves the page count");
    let range_label = "Slides";
    h.get_by_role_and_label(Role::TextInput, range_label).click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, range_label).type_text("9");
    h.run_steps(2);
    assert!(page_button(&h, "Print").accesskit_node().is_disabled());
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, range_label).type_text("1-2");
    h.run_steps(2);
    assert!(!page_button(&h, "Print").accesskit_node().is_disabled());
    page_button(&h, "Print").click();
    h.step();
    let url = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.as_str()),
            _ => None,
        })
        .expect("Print emits an OpenUrl command");
    let path = url.strip_prefix("file://").expect("the print viewer opens a local PDF");
    #[cfg(windows)]
    let path = path.strip_prefix('/').unwrap_or(path);
    let printed = Path::new(path);
    assert!(printed.starts_with(std::env::temp_dir()));
    assert!(std::fs::read(printed).unwrap().starts_with(b"%PDF"));
}

#[test]
fn print_slides_follow_the_settings() {
    let mut s = Session::with_new();
    for _ in 0..4 {
        s.execute("slide.new", &json!({})).unwrap();
    }
    s.execute("slide.hide", &json!({"index": 2})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let mut bs = Backstage::new(Page::Print, (1, Some(0)));
    assert_eq!(print_slides(&doc, &bs, 0).unwrap(), vec![0, 1, 3, 4]);
    bs.print_hidden = true;
    assert_eq!(print_slides(&doc, &bs, 0).unwrap().len(), 5);
    bs.print_scope = PrintScope::Current;
    assert_eq!(print_slides(&doc, &bs, 2).unwrap(), vec![2], "the current slide prints even when hidden");
    bs.print_scope = PrintScope::Custom;
    bs.print_range = "2-4".into();
    bs.print_hidden = false;
    assert_eq!(print_slides(&doc, &bs, 0).unwrap(), vec![1, 3]);
    bs.print_layout = "h6";
    assert_eq!(print_params(&bs, &[1, 3])["perPage"], 6);
    assert_eq!(print_params(&bs, &[1, 3])["layout"], "handouts");
    assert_eq!(print_params(&bs, &[1])["paper"], "letter");
    assert_eq!(print_page_size(&bs, &doc), (612.0, 792.0));
    bs.print_paper = "a4";
    bs.print_landscape = true;
    assert_eq!(print_params(&bs, &[1])["orientation"], "landscape");
    let (w, h) = print_page_size(&bs, &doc);
    assert!((w - 841.89).abs() < 0.01 && (h - 595.28).abs() < 0.01);
    bs.print_layout = "slides";
    assert_eq!(print_page_size(&bs, &doc), (doc.slide_size.width as f32, doc.slide_size.height as f32), "slides print slide-shaped");
}

#[test]
fn imported_powerpoint_offers_its_own_folder_for_the_first_native_save() {
    let root = std::env::temp_dir().join("deckcraft-powerpoint-origin");
    let first_dir = root.join("First");
    let second_dir = root.join("Second");
    let output_dir = root.join("Chosen");
    let first_ppt = first_dir.join("Talk.ppt");
    let second_ppt = second_dir.join("Other.ppt");
    let saved = output_dir.join("Renamed.deckcraft");
    let original = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../ppt/tests/fixtures/old-talk.pps")).to_vec();
    let answers = [
        Picked::Paths(vec![second_ppt.clone()]),
        Picked::Cancelled,
        Picked::Saved { path: saved.clone(), file_type: None },
        Picked::Cancelled,
        Picked::Cancelled,
        Picked::Cancelled,
    ];
    let files = Arc::new(ScriptedFiles::answering(answers).with_file(&first_ppt, original.clone()).with_file(&second_ppt, original.clone()));
    let mut h = harness(Session::new(), files.clone());

    assert!(h.state_mut().open_from_system(&[first_ppt.to_str().unwrap().to_owned()]).is_empty());
    let first_uid = h.state().session.active().unwrap().uid;
    assert!(h.state().session.active().unwrap().path.is_none(), "legacy PowerPoint is an import, not a writable association");

    h.state_mut().run("app.openDialog", json!({})).unwrap();
    h.run_steps(3);
    wait_for_open(&mut h, "the second import to open", |h| {
        h.state().session.documents().len() == 2 && h.state().session.active().is_some_and(|doc| doc.uid != first_uid && doc.title() == "Other")
    });
    let second = h.state().session.active().unwrap();
    assert_eq!(second.title(), "Other");
    assert!(second.path.is_none());
    let second_uid = second.uid;

    let first = h.state().session.documents().iter().position(|doc| doc.uid == first_uid).unwrap();
    h.state_mut().session.set_active(first);
    h.state_mut().run("slide.new", json!({})).unwrap();
    let expected_slides = h.state().session.active().unwrap().doc.slides.len();
    for expected_saved in [false, true] {
        h.key_press_modifiers(Modifiers::COMMAND, Key::S);
        h.run_steps(3);
        let request = files.requests().last().cloned().unwrap();
        assert_eq!(request.kind, PickKind::Save);
        assert_eq!(request.directory.as_deref(), Some(first_dir.as_path()), "Browse of the second document must not redirect the first");
        assert_eq!(request.file_name.as_deref(), Some("Talk.deckcraft"));
        assert_eq!(files.file(&first_ppt), Some(original.clone()));
        assert_eq!(files.file(&saved).is_some(), expected_saved);
        if !expected_saved {
            assert!(files.written().is_empty());
            assert!(h.state().session.active().unwrap().path.is_none());
            assert!(h.state().session.active().unwrap().is_dirty());
        }
    }
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), saved.to_str());
    let written = files.file(&saved).unwrap();
    let reopened = deckcraft_engine::cmd::file::open_presentation(saved.to_str().unwrap(), &written).unwrap();
    assert_eq!(reopened.slides.len(), expected_slides);

    h.state_mut().run("slide.new", json!({})).unwrap();
    let requests = files.requests().len();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(3);
    assert_eq!(files.requests().len(), requests, "subsequent Save goes directly to the chosen destination");
    assert_ne!(files.file(&saved), Some(written));

    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    h.run_steps(3);
    assert_eq!(files.requests().last().unwrap().directory.as_deref(), Some(output_dir.as_path()));

    let second = h.state().session.documents().iter().position(|doc| doc.uid == second_uid).unwrap();
    h.state_mut().session.set_active(second);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    h.run_steps(3);
    let request = files.requests().last().cloned().unwrap();
    assert_eq!(request.directory.as_deref(), Some(second_dir.as_path()));
    assert_eq!(request.file_name.as_deref(), Some("Other.deckcraft"));
    assert_eq!(files.file(&second_ppt), Some(original));
    assert!(h.state().session.active().unwrap().path.is_none());

    h.state_mut().run("file.new", json!({})).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(3);
    let request = files.requests().last().cloned().unwrap();
    assert_eq!(request.kind, PickKind::Save);
    assert!(request.directory.is_none(), "a new presentation has no PowerPoint origin");
}

#[test]
fn native_powerpoint_save_as_supplies_the_source_folder_only_for_powerpoint_documents() {
    let directory = std::env::temp_dir().join("deckcraft-powerpoint-save-as-origin");
    let path = directory.join("Talk.pptx");
    let standalone = directory.join("Standalone.deckcraft");
    let session = Session::with_new();
    let original = deckcraft_engine::cmd::file::save_bytes(&session.doc().unwrap().doc, "pptx").unwrap();
    let standalone_bytes = deckcraft_engine::cmd::file::save_bytes(&session.doc().unwrap().doc, "deckcraft").unwrap();
    let files = Arc::new(
        ScriptedFiles::answering([Picked::Cancelled, Picked::Cancelled]).with_file(&path, original.clone()).with_file(&standalone, standalone_bytes),
    );
    let mut h = harness(Session::new(), files.clone());
    h.state_mut().open_path(path.to_str().unwrap()).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(3);
    assert!(files.requests().is_empty(), "ordinary Save of an intact local PPTX writes in place");
    assert_ne!(files.file(&path), Some(original));

    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    h.run_steps(3);
    let request = files.requests().last().cloned().unwrap();
    assert_eq!(request.directory.as_deref(), Some(directory.as_path()));
    assert_eq!(request.file_name.as_deref(), Some("Talk.deckcraft"));
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), path.to_str());

    h.state_mut().open_path(standalone.to_str().unwrap()).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    h.run_steps(3);
    let request = files.requests().last().cloned().unwrap();
    assert_eq!(request.file_name.as_deref(), Some("Standalone.deckcraft"));
    assert!(request.directory.is_none(), "standalone DeckCraft Save As keeps the picker fallback");
}

#[test]
fn byte_only_powerpoint_open_does_not_suggest_a_native_directory() {
    let files = Arc::new(ScriptedFiles::answering([Picked::Cancelled]).in_browser());
    let mut h = harness(Session::new(), files.clone());
    let legacy = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../ppt/tests/fixtures/old-talk.pps"));
    h.state_mut().open_from_host(Some("Talk.ppt"), legacy);
    assert!(h.state().session.active().unwrap().powerpoint_source_directory.is_none());
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(3);
    let request = files.requests().last().cloned().unwrap();
    assert!(request.directory.is_none(), "a byte-only browser open does not supply a local folder");
    assert_eq!(request.file_name.as_deref(), Some("Talk.deckcraft"));
}

#[test]
fn print_preview_fits_vertically_at_desktop_sizes() {
    for (width, height) in [(1440.0_f32, 900.0_f32), (1024.0_f32, 680.0_f32)] {
        let mut session = Session::with_new();
        for _ in 0..4 {
            session.execute("slide.new", &json!({})).unwrap();
        }
        let mut h = crate::test_harness::harness_with(
            session,
            Services::default(),
            Harness::builder().with_size(egui::vec2(width, height)).with_step_dt(1.0 / 60.0),
            |platform| platform.host = platform.host.with_files(Arc::new(ScriptedFiles::new())),
        );
        h.state_mut().open_backstage(Page::Print);
        h.state_mut().backstage.as_mut().unwrap().print_layout = "h4";
        h.run_steps(3);
        let preview = h.get_by_role_and_label(Role::Image, "Print preview").rect();
        assert!(preview.height() >= 160.0, "at {width}x{height}: preview height {}", preview.height());
        assert!(preview.bottom() <= height - 40.0, "at {width}x{height}: preview bottom {} leaves no room for the pager", preview.bottom());
    }
}

#[test]
fn document_qat_items_are_disabled_and_hidden_in_backstage() {
    let mut h = new_app();
    let in_title_bar = |node: Node<'_>| node.accesskit_node().bounding_box().is_some_and(|bounds| bounds.y1 <= 44.0);
    let title_bar_has = |h: &Harness<'_, SlideApp>, label: &str| h.query_all_by(|node| node.label().as_deref() == Some(label)).any(in_title_bar);

    assert!(crate::qat::is_enabled(h.state(), "file.save"));
    assert!(crate::qat::is_enabled(h.state(), "app.exportDialog"));
    assert!(crate::qat::is_enabled(h.state(), "show.fromStart"));
    assert!(title_bar_has(&h, "Save"));

    h.state_mut().open_backstage(Page::Home);
    h.run_steps(2);
    assert!(crate::qat::is_enabled(h.state(), "app.home"));
    assert!(!crate::qat::is_enabled(h.state(), "file.save"));
    assert!(!crate::qat::is_enabled(h.state(), "app.exportDialog"));
    assert!(!crate::qat::is_enabled(h.state(), "show.fromStart"));
    assert!(!title_bar_has(&h, "Save"), "document Save QAT button is hidden in Backstage");
    assert!(!title_bar_has(&h, "Start from Beginning"), "Start from Beginning QAT button is hidden in Backstage");

    h.state_mut().close_backstage();
    h.run_steps(2);
    assert!(crate::qat::is_enabled(h.state(), "file.save"));
    assert!(title_bar_has(&h, "Save"));
}
