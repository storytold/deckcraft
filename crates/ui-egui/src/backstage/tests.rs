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

fn wait_for_open(h: &mut Harness<'_, SlideApp>) {
    for _ in 0..500 {
        h.run_steps(1);
        if h.state().opening.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.run_steps(3);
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
    wait_for_open(&mut h);
    assert_eq!(h.state().session.documents().len(), 2);
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(path.as_str()));
    assert!(h.state().backstage.is_none());
    assert_eq!(h.state().ui.recent.first(), Some(&path));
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
    wait_for_open(&mut h);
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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn direct_print_reports_the_spooler_failure_and_keeps_the_viewer() {
    use craft::print::spool::{Pending, Spool, SpoolBackend};
    use craft::print::{Error, Job, Printer};

    struct RejectingPrinter;

    impl SpoolBackend for RejectingPrinter {
        fn printers(&self) -> Option<Vec<Printer>> {
            Some(vec![Printer { name: "Test printer".into(), default: true, description: String::new(), two_sided: None }])
        }

        fn prepare(&self, pdf: Vec<u8>, job: Job) -> Pending {
            assert!(pdf.starts_with(b"%PDF"));
            assert_eq!(job.printer.as_deref(), Some("Test printer"));
            Pending {
                cancel: Box::new(|| true),
                run: Box::new(|| Err(Error::Spool("test queue refused the print job".into()))),
                waits_after_cancel: false,
            }
        }
    }

    let mut h = new_app();
    h.state_mut().print_spool = Some(Spool::with_backend(Arc::new(craft::host::InlineJobs), Arc::new(RejectingPrinter)));
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(3);
    page_button(&h, "Print").click();
    h.run_steps(3);
    assert!(h.state().status.as_ref().is_some_and(|(message, _)| message.contains("test queue refused the print job")));
    assert!(h.query_by_label("Open as PDF instead").is_some());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn print_from_quick_access_opens_settings_and_job_feedback_survives_leaving() {
    let mut h = new_app();
    h.state_mut().enable_direct_print();
    h.state_mut().run("app.qat", json!({"add": "app.print", "label": "Print"})).unwrap();
    let index = h.state().ui.qat.iter().position(|q| q.id == "app.print").unwrap();
    assert!(crate::qat::run_index(h.state_mut(), index));
    assert_eq!(page(&h), Some(Page::Print));
    assert!(h.state().print_receipt.is_none());

    let (sender, receiver) = std::sync::mpsc::channel();
    h.state_mut().print_receipt = Some(("Studio printer".into(), receiver));
    h.state_mut().run("app.backstage", json!({"on": false})).unwrap();
    assert_eq!(page(&h), None);
    sender.send(Err("queue rejected these sheets".into())).unwrap();
    h.run_steps(3);
    assert!(h.state().print_receipt.is_none());
    assert!(h.state().status.as_ref().is_some_and(|(message, _)| message.contains("queue rejected these sheets")));
}

#[cfg(target_os = "linux")]
#[test]
fn direct_print_to_private_cups_from_quick_access() {
    use std::os::unix::fs::FileTypeExt as _;
    use std::time::{Duration, Instant};

    if std::env::var("DECKCRAFT_PRIVATE_CUPS").as_deref() != Ok("1") {
        return;
    }
    let server = PathBuf::from(std::env::var_os("CUPS_SERVER").expect("private CUPS socket"));
    let state_dir = server.parent().and_then(Path::parent).expect("private CUPS state directory");
    assert!(server.ends_with("socket/cups.sock"));
    assert!(state_dir.starts_with("/run/cups") || state_dir.starts_with("/var/spool/cups"));
    assert!(state_dir.file_name().unwrap().to_string_lossy().starts_with("craft-print-acceptance."));
    assert!(std::fs::metadata(server).unwrap().file_type().is_socket());
    let queue = "craft-print-capture";

    let mut session = Session::with_new();
    session.execute("design.background", &json!({"index": 0, "color": "#e02020"})).unwrap();
    session.execute("slide.new", &json!({"layout": "blank"})).unwrap();
    session.execute("design.background", &json!({"index": 1, "color": "#2040e0"})).unwrap();
    let mut h = harness(session, Arc::new(ScriptedFiles::new()));
    h.state_mut().enable_direct_print();
    h.state_mut().run("app.qat", json!({"add": "app.print", "label": "QA Quick Print"})).unwrap();
    h.run_steps(3);
    h.get_by_label("QA Quick Print").click();
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Print));
    assert!(h.state().print_receipt.is_none());

    let deadline = Instant::now() + Duration::from_secs(20);
    while page_button(&h, "Print").accesskit_node().is_disabled() {
        assert!(Instant::now() < deadline, "Print never became ready on the private queue");
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    page_button(&h, "Print").click();
    h.step();
    h.state_mut().run("app.backstage", json!({"on": false})).unwrap();
    assert_eq!(page(&h), None);

    let deadline = Instant::now() + Duration::from_secs(20);
    while h.state().print_receipt.is_some() {
        assert!(Instant::now() < deadline, "the native Spool did not finish");
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
    let (status, _) = h.state().status.as_ref().expect("print job feedback");
    let receipt = status.strip_prefix(&format!("Sent to {queue}: request id is {queue}-")).unwrap_or_else(|| panic!("{status}"));
    assert!(receipt.parse::<u32>().is_ok_and(|id| id > 0), "{status}");
    println!("DECKCRAFT_RECEIPT={queue}-{receipt}");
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
