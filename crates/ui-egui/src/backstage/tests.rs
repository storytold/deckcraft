//! The File tab (Backstage, #76) through real egui input: the File tab, Alt+F and Esc, every page,
//! and the commands its pages run.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::rc::Rc;

use deckcraft_engine::Session;
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::backstage::{Backstage, NAV_W, Nav, Page, PrintScope, entries, format_bytes, print_page_size, print_params, print_slides, split_path};
use crate::{Services, SlideApp};

fn harness(app: SlideApp) -> Harness<'static, SlideApp> {
    harness_with_dt(app, 0.25)
}

fn harness_with_dt(app: SlideApp, dt: f32) -> Harness<'static, SlideApp> {
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1400.0, 900.0))
        .with_step_dt(dt)
        .build_ui_state(
            move |ui, app: &mut SlideApp| {
                // Kittest disables animation after context setup; enable it in the timed fixture.
                if dt < 0.1 {
                    ui.ctx().all_styles_mut(|style| style.animation_time = 0.15);
                }
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    // The app keeps asking for frames, so step instead of run().
    h.run_steps(3);
    h
}

fn new_app() -> SlideApp {
    SlideApp::new(Session::with_new(), Services::default())
}

/// A folder of its own for one test's files.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("deckcraft-backstage-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Desktop services whose Save dialog answers with `dir`/<suggested name> and records the names.
fn saving_into(dir: &std::path::Path) -> (Services, Rc<RefCell<Vec<String>>>) {
    let asked: Rc<RefCell<Vec<String>>> = Default::default();
    let log = asked.clone();
    let dir = dir.to_path_buf();
    let services = Services {
        pick_save: Some(Box::new(move |suggested: &str| {
            log.borrow_mut().push(suggested.to_string());
            Some(dir.join(suggested).to_string_lossy().to_string())
        })),
        ..Default::default()
    };
    (services, asked)
}

/// Is `r` in the side menu (the harness insets the window by its default margin)?
fn in_nav(r: egui::Rect) -> bool {
    r.left() < 20.0 && r.right() <= NAV_W + 20.0
}

/// Clicks the button called `label` on the page (not the side menu's entry of the same name).
fn click_on_page(h: &Harness<'_, SlideApp>, label: &str) {
    let node = h
        .query_all_by_role_and_label(Role::Button, label)
        .find(|n| !in_nav(n.rect()))
        .or_else(|| h.query_all_by_label(label).find(|n| !in_nav(n.rect())));
    node.unwrap_or_else(|| panic!("no “{label}” button on the page")).click();
}

/// Clicks the side menu's entry called `label`.
fn click_nav(h: &Harness<'_, SlideApp>, label: &str) {
    let node = h.query_all_by_label(label).find(|n| in_nav(n.rect()));
    node.unwrap_or_else(|| panic!("no “{label}” in the side menu")).click();
}

fn page(h: &Harness<'_, SlideApp>) -> Option<Page> {
    h.state().backstage.as_ref().map(|b| b.page)
}

#[test]
fn page_ids_round_trip_and_unknown_ids_are_refused() {
    for p in Page::ALL {
        assert_eq!(Page::parse(p.id()), Some(p));
    }
    assert_eq!(Page::parse(" SAVEAS "), Some(Page::SaveAs));
    assert_eq!(Page::parse("account"), Some(Page::About));
    assert_eq!(Page::parse("about"), Some(Page::About));
    assert_eq!(Page::parse("share"), None);
    assert_eq!(Page::parse(""), None);
    let (top, bottom) = entries(false);
    assert_eq!(top, vec![Nav::Page(Page::Home), Nav::Page(Page::New), Nav::Page(Page::Open)], "the start screen has no presentation pages");
    assert_eq!(bottom, vec![Nav::Page(Page::About), Nav::Options]);
    assert_eq!(entries(true).0.len(), 9);
    assert_eq!(split_path("/home/me/Talk.pptx"), ("Talk.pptx".into(), "/home/me".into()));
    assert_eq!(format_bytes(512), "512 bytes");
    assert_eq!(format_bytes(33_485), "32.7 KB");
}

/// The File tab opens Home in place of the ribbon; Esc and the back arrow return.
#[test]
fn the_file_tab_opens_the_backstage_and_esc_or_back_returns() {
    let mut h = harness(new_app());
    assert!(h.query_by_label("Blank Presentation").is_none(), "the slide shows first");
    h.get_by_label("File").click();
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Home));
    assert!(h.state().backstage_open());
    assert!(h.query_by_label("Blank Presentation").is_some(), "Home offers new presentations");
    assert!(h.query_by_label("File").is_none(), "the ribbon is hidden");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().backstage_open(), "Esc goes back to the slide");
    assert!(h.query_by_label("File").is_some());

    h.get_by_label("File").click();
    h.run_steps(3);
    h.get_by_label("Back").click();
    h.run_steps(3);
    assert!(!h.state().backstage_open(), "so does the back arrow");
    assert_eq!(h.state().session.documents().len(), 1, "nothing was created or closed");
}

/// Alt+F opens it with the keyboard in the side menu; arrows walk it (pages show as they get the
/// focus); Enter runs an action; Esc goes back.
#[test]
fn alt_f_arrows_enter_and_esc_drive_the_side_menu() {
    let mut h = harness(new_app());
    h.key_press_modifiers(Modifiers::ALT, Key::F);
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Home));
    assert_eq!(h.state().backstage.as_ref().and_then(|b| b.focus), Some(0));
    for want in [Page::New, Page::Open, Page::Info] {
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        assert_eq!(page(&h), Some(want));
    }
    // Save has the focus now; the page stays Info until it is run.
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(page(&h), Some(Page::Info));
    // A presentation that was never saved goes to Save As, as in PowerPoint.
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(page(&h), Some(Page::SaveAs));
    // Up from the top wraps to Options at the bottom.
    for _ in 0..20 {
        h.key_press(Key::ArrowUp);
    }
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(!h.state().backstage_open());
    assert!(!h.state().session.active().unwrap().is_dirty(), "the keys never reached the slide");
}

/// Every page draws its own content.
#[test]
fn every_page_renders() {
    let mut h = harness(new_app());
    let last_theme = deckcraft_model::theme::builtin_themes().last().map(|t| t.name.clone()).unwrap();
    let checks: [(Page, &str); 8] = [
        (Page::Home, "Recent"),
        (Page::New, &last_theme),
        (Page::Open, "Browse"),
        (Page::Info, "Hidden slides"),
        (Page::SaveAs, "Not saved yet"),
        (Page::Print, "Print Hidden Slides"),
        (Page::Export, "Create PDF Document"),
        (Page::About, "Credits"),
    ];
    for (p, marker) in checks {
        h.state_mut().run("app.backstage", json!({"page": p.id()})).unwrap();
        h.run_steps(3);
        assert_eq!(page(&h), Some(p));
        assert!(h.query_all_by_label_contains(marker).next().is_some(), "{} shows “{marker}”", p.label());
        let selected = h.query_all_by_label(p.label()).any(|n| in_nav(n.rect()));
        assert!(selected, "{} is in the side menu", p.label());
    }
    assert!(h.state_mut().run("app.backstage", json!({"page": "share"})).is_err(), "Share (cloud) isn't offered");
}

/// In a window narrower than the page's maximum width the New tiles stay inside the right margin (#1421).
#[test]
fn new_tiles_keep_the_right_margin_in_a_narrow_window() {
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1000.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        new_app(),
    );
    h.state_mut().run("app.backstage", json!({"page": "new"})).unwrap();
    h.run_steps(3);
    let tiles = ["DeckCraft", "Harbor", "Ember", "Meadow", "Nocturne", "Paper", "Briefing"];
    for label in tiles {
        let r = h.get_by_label(label).rect();
        assert!(r.right() <= 1000.0 - 36.0, "{label} ends at {}, inside the 36pt right margin", r.right());
    }
}

/// A starter template from File › New opens its deck and leaves the File tab.
#[test]
fn new_template_opens_a_starter_deck() {
    let mut h = harness(new_app());
    h.state_mut().run("app.backstage", json!({"page": "new"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Briefing").click();
    h.run_steps(3);
    let doc = &h.state().session.active().unwrap().doc;
    assert_eq!(doc.masters[0].theme.name, "Harbor");
    assert_eq!(doc.slides[0].title(), "Weekly briefing");
    assert_eq!(doc.slides.len(), 5);
    assert!(h.state().backstage.is_none(), "the starter deck shows");
}

/// New and Home create presentations, which leaves the File tab.
#[test]
fn new_creates_a_presentation() {
    let mut h = harness(new_app());
    h.state_mut().run("app.backstage", json!({"page": "new"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Blank Presentation").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 2);
    assert!(h.state().backstage.is_none(), "the new presentation shows");

    let theme = deckcraft_model::theme::builtin_themes().into_iter().nth(1).unwrap();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_label(&theme.name).click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 3);
    assert_eq!(h.state().session.active().unwrap().doc.masters[0].theme.name, theme.name);
    assert!(h.state().backstage.is_none());
}

/// Open lists recent presentations by name (filtered by the search box) and opens one.
#[test]
fn open_lists_recent_files_and_opens_one() {
    let dir = temp_dir("open");
    let path = dir.join("Quarterly review.pptx").to_string_lossy().to_string();
    let mut s = Session::with_new();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.recent = vec![path.clone(), dir.join("Other.pptx").to_string_lossy().to_string()];
    let mut h = harness(app);
    h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("Other.pptx").is_some());
    h.state_mut().backstage.as_mut().unwrap().query = "quarter".into();
    h.run_steps(2);
    assert!(h.query_by_label("Other.pptx").is_none(), "the search box filters by name");
    h.get_by_label("Quarterly review.pptx").click();
    h.run_steps(1);
    // The file is read in the background (#350); its progress window shows meanwhile.
    for _ in 0..300 {
        if h.state().opening.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.run_steps(1);
    }
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 2);
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(path.as_str()));
    assert!(h.state().backstage.is_none(), "the opened presentation shows");
    assert_eq!(h.state().ui.recent.first(), Some(&path));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save As saves through the Save dialog and the presentation takes the new file; Export writes
/// copies (PDF, another file type) and leaves the presentation's own file alone.
#[test]
fn save_as_and_export_run_the_file_commands() {
    let dir = temp_dir("saveas");
    let (services, asked) = saving_into(&dir);
    let mut h = harness(SlideApp::new(Session::with_new(), services));
    let title = h.state().session.active().unwrap().title();

    // Save on a presentation without a file goes to Save As.
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    click_nav(&h, "Save");
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::SaveAs));
    click_on_page(&h, "Save");
    h.run_steps(3);
    let pptx = dir.join(format!("{title}.pptx")).to_string_lossy().to_string();
    assert!(std::path::Path::new(&pptx).is_file(), "saved as PowerPoint by default");
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(pptx.as_str()));
    assert!(h.state().backstage.is_none(), "a save returns to the slide");

    // Export › Create PDF Document.
    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    click_on_page(&h, "Create PDF");
    h.run_steps(3);
    let pdf = std::fs::read(dir.join(format!("{title}.pdf"))).unwrap();
    assert!(pdf.starts_with(b"%PDF"));

    // Export › Change File Type › Outline.
    click_on_page(&h, "Change File Type");
    h.run_steps(3);
    click_on_page(&h, "Outline (*.txt)");
    h.run_steps(2);
    click_on_page(&h, "Save As");
    h.run_steps(3);
    assert!(dir.join(format!("{title}.txt")).is_file());
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(pptx.as_str()), "exports are copies");
    assert_eq!(*asked.borrow(), vec![format!("{title}.pptx"), format!("{title}.pdf"), format!("{title}.txt")]);

    // Save with a file saves in place and goes back.
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    click_nav(&h, "Save");
    h.run_steps(3);
    assert!(!h.state().session.active().unwrap().is_dirty());
    assert!(h.state().backstage.is_none());
    assert_eq!(asked.borrow().len(), 3, "no Save dialog for a presentation with a file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export › Change File Type › PNG offers "Transparent background" (#784): the PNG it saves
/// leaves the slide background out. Other types don't show the option.
#[test]
fn change_file_type_png_can_leave_the_background_transparent() {
    let dir = temp_dir("png-clear");
    let (services, _) = saving_into(&dir);
    let mut h = harness(SlideApp::new(Session::with_new(), services));
    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    click_on_page(&h, "Change File Type");
    h.run_steps(3);
    assert!(h.query_by_label("Transparent background").is_none(), "only PNG has the option");
    click_on_page(&h, "PNG Picture (*.png)");
    h.run_steps(2);
    h.get_by_label("Transparent background").click();
    h.run_steps(2);
    assert!(h.state().backstage.as_ref().is_some_and(|b| b.png_transparent));
    click_on_page(&h, "Save As");
    h.run_steps(3);
    let title = h.state().session.active().unwrap().title();
    let png = std::fs::read(dir.join(format!("{title}.png"))).unwrap();
    let img = deckcraft_render::decode_image(&png).unwrap();
    assert_eq!(img.get_pixel(2, 2).0[3], 0, "the background is left out");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export › Change File Type exports every slide as its own picture, PNG or JPEG (#2019).
#[test]
fn change_file_type_exports_all_slides_as_pictures() {
    let dir = temp_dir("all-slides");
    let (services, asked) = saving_into(&dir);
    let mut h = harness(SlideApp::new(Session::with_new(), services));
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("slide.new", json!({})).unwrap();
    let title = h.state().session.active().unwrap().title();
    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    click_on_page(&h, "Change File Type");
    h.run_steps(3);
    click_on_page(&h, "JPEG Pictures, all slides (*.jpg)");
    h.run_steps(2);
    assert!(h.query_by_label("Transparent background").is_none(), "JPEG has no transparency");
    click_on_page(&h, "Save As");
    h.run_steps(3);
    for k in 1..=3 {
        let jpg = std::fs::read(dir.join(format!("{title}{k}.jpg"))).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8]), "slide {k} is a JPEG");
    }
    assert!(!dir.join(format!("{title}4.jpg")).exists(), "one picture per slide");

    h.state_mut().run("app.backstage", json!({"page": "export"})).unwrap();
    h.run_steps(3);
    click_on_page(&h, "Change File Type");
    h.run_steps(3);
    click_on_page(&h, "PNG Pictures, all slides (*.png)");
    h.run_steps(2);
    h.get_by_label("Transparent background").click();
    h.run_steps(2);
    click_on_page(&h, "Save As");
    h.run_steps(3);
    for k in 1..=3 {
        let png = std::fs::read(dir.join(format!("{title}{k}.png"))).unwrap();
        let img = deckcraft_render::decode_image(&png).unwrap();
        assert_eq!(img.get_pixel(2, 2).0[3], 0, "slide {k} leaves the background out");
    }
    assert_eq!(*asked.borrow(), vec![format!("{title}.jpg"), format!("{title}.png")]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save As shows every type in its open list: the last one is picked by a click, not hidden
/// below the list's default height (#2019).
#[test]
fn save_as_type_list_shows_every_type() {
    let mut h = harness(new_app());
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Save as type").click();
    h.run_steps(3);
    let (last, label, _) = crate::backstage::SAVE_TYPES[crate::backstage::SAVE_TYPES.len() - 1];
    h.get_by_label(label).click();
    h.run_steps(3);
    assert_eq!(h.state().backstage.as_ref().map(|b| b.file_type), Some(last));
}

/// Close closes a saved presentation at once and asks about unsaved changes first.
#[test]
fn close_closes_and_asks_about_unsaved_changes() {
    let mut h = harness(new_app());
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    click_nav(&h, "Close");
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 0);
    assert_eq!(page(&h), Some(Page::Home), "the start screen shows");
    assert!(h.query_by_label("Back").is_none() && h.query_by_label("Close").is_none(), "nothing to go back to or close");

    // Unsaved: Cancel keeps it, Don't Save closes it.
    h.get_by_label("Blank Presentation").click();
    h.run_steps(3);
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.state_mut().run("app.backstage", json!({})).unwrap();
    h.run_steps(3);
    click_nav(&h, "Close");
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("close"));
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 1);
    assert!(h.state().backstage_open(), "Cancel leaves the File tab as it was");
    click_nav(&h, "Close");
    h.run_steps(3);
    h.get_by_label("Don't Save").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 0);
}

/// Ctrl+W asks too (it used to close unsaved presentations without a word).
#[test]
fn ctrl_w_asks_before_closing_unsaved_changes() {
    let mut h = harness(new_app());
    h.state_mut().run("slide.new", json!({})).unwrap();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("close"));
}

/// Framed by a page that keeps the files (`?host=parent`), the Close prompt's Save is a real save:
/// when the page doesn't get the file the presentation stays open with its changes, and when it
/// does the presentation closes. (A plain browser download closes either way.)
#[test]
fn host_close_prompt_keeps_the_presentation_when_the_save_fails() {
    for fail in [true, false] {
        let services = Services {
            host_save: Some(Box::new(move |_: &str, _: &[u8], _: bool| if fail { Err("the page is gone".into()) } else { Ok(()) })),
            download: Some(Box::new(|_: &str, _: &[u8]| {})),
            ..Default::default()
        };
        let mut h = harness(SlideApp::new(Session::with_new(), services));
        h.state_mut().run("slide.new", json!({})).unwrap();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::W);
        h.run_steps(3);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("close"));
        // Enter is the prompt's Save.
        h.key_press(Key::Enter);
        h.run_steps(3);
        assert!(h.state().dialog.is_none(), "fail={fail}");
        let open = h.state().session.documents().len();
        assert_eq!(open, usize::from(fail), "fail={fail}: open presentations");
        if fail {
            assert!(h.state().session.active().unwrap().is_dirty());
        }
    }
}

/// Framed by a page that keeps the files, Save As › Save under the presentation's own name goes
/// back to the slide once the page has the file. The bug this prevents: that save leaves the
/// file and the dirty flag as they were, so the Save As page stayed open and a second click sent
/// the file again.
#[test]
fn host_save_as_under_the_same_name_returns_to_the_slide() {
    let got: Rc<RefCell<Vec<(String, bool)>>> = Default::default();
    let saves = got.clone();
    let services = Services {
        host_save: Some(Box::new(move |name: &str, _: &[u8], save_as: bool| {
            saves.borrow_mut().push((name.to_string(), save_as));
            Ok(())
        })),
        download: Some(Box::new(|_: &str, _: &[u8]| {})),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::new(), services);
    app.start_for_host().unwrap();
    let deck = deckcraft_engine::cmd::file::save_bytes(&Session::with_new().doc().unwrap().doc, "pptx").unwrap();
    app.open_from_host(Some("deck.pptx"), &deck);
    let mut h = harness(app);
    h.state_mut().run("app.backstage", json!({"page": "saveAs"})).unwrap();
    h.run_steps(3);
    click_on_page(&h, "Save");
    h.run_steps(3);
    assert_eq!(*got.borrow(), [("deck.pptx".to_string(), true)]);
    assert!(h.state().backstage.is_none(), "the save returns to the slide");
}

/// Info shows the presentation's counts and properties, and edits them through file.properties.
#[test]
fn info_shows_and_edits_the_properties() {
    let mut app = new_app();
    app.run("file.properties", json!({"title": "Quarterly", "keywords": "sales"})).unwrap();
    app.run("slide.new", json!({})).unwrap();
    app.run("slide.hide", json!({})).unwrap();
    let mut h = harness(app);
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Title").value().as_deref(), Some("Quarterly"));
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Tags").value().as_deref(), Some("sales"));
    assert!(h.query_all_by_label("Not saved yet").next().is_some());
    let author = h.get_by_role_and_label(Role::TextInput, "Author");
    author.click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Author").type_text("Ada");
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().doc.props.author, "Ada");
    // Esc in a field leaves the field; the next one goes back.
    assert!(h.state().backstage_open());
}

/// Leaving a property field with a click on another field keeps what was typed.
#[test]
fn info_keeps_a_property_draft_when_another_field_is_clicked() {
    let mut h = harness(new_app());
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

/// Save straight from a property field saves what was typed (the side menu acts before the field
/// is drawn again).
#[test]
fn info_saves_a_property_draft_when_save_is_clicked() {
    let dir = temp_dir("info-save");
    let path = dir.join("Draft.pptx").to_string_lossy().to_string();
    let mut s = Session::with_new();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    let mut h = harness(SlideApp::new(s, Services::default()));
    h.state_mut().run("app.backstage", json!({"page": "info"})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Author").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Author").type_text("Ada");
    h.run_steps(2);
    click_nav(&h, "Save");
    h.run_steps(3);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.doc.props.author, "Ada");
    assert!(!doc.is_dirty(), "the author went into the saved file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// With nothing open the File tab is the start screen: Home, New and Open, no back arrow, and Esc
/// has nowhere to go.
#[test]
fn the_start_screen_is_file_home() {
    let mut h = harness(SlideApp::new(Session::new(), Services::default()));
    assert_eq!(page(&h), Some(Page::Home));
    assert!(h.query_by_label("Back").is_none());
    assert!(h.query_all_by_label("Info").next().is_none());
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(page(&h), Some(Page::Home));
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(page(&h), Some(Page::New));
    assert!(h.state_mut().run("app.backstage", json!({"page": "print"})).is_err(), "nothing to print");
    h.get_by_label("Blank Presentation").click();
    h.run_steps(3);
    assert_eq!(h.state().session.documents().len(), 1);
    assert!(h.state().backstage.is_none());
}

/// The start screen is not a hidden slide: typing, pasting and IME events must not create or
/// edit a presentation while the File-tab navigation keys still work.
#[test]
fn start_screen_ignores_text_paste_and_ime_while_file_keys_navigate() {
    let mut h = harness(SlideApp::new(Session::new(), Services::default()));
    assert_eq!(page(&h), Some(Page::Home));
    h.input_mut().events.extend([
        egui::Event::Text("x".into()),
        egui::Event::Paste("pasted".into()),
        egui::Event::Ime(egui::ImeEvent::Preedit { text: "あ".into(), active_range_chars: None }),
        egui::Event::Ime(egui::ImeEvent::Commit("あ".into())),
        egui::Event::Key { key: Key::ArrowDown, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::default() },
    ]);
    h.run_steps(2);
    assert!(h.state().session.active().is_none(), "no typing or IME event opened a presentation");
    assert!(h.state().session.documents().is_empty(), "the start screen has no slide to edit");
    assert!(h.state().status.is_none(), "typing, paste and IME were ignored, not run and refused");
    assert_eq!(page(&h), Some(Page::New), "the File-tab arrow still navigates");
    assert!(h.output().platform_output.ime.is_none(), "the start screen publishes no input-method descriptor");
}

/// The start screen keeps the shortcuts that open something in the app: the command palette and
/// Preferences. Both are in-app windows, so no native dialog is involved.
#[test]
fn start_screen_opens_the_palette_and_preferences() {
    let mut h = harness(SlideApp::new(Session::new(), Services::default()));
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
    h.run_steps(3);
    assert!(h.state().palette.is_some(), "Ctrl+Shift+P opens the command palette");
    assert!(h.state().session.active().is_none(), "without creating a presentation");

    let mut h = harness(SlideApp::new(Session::new(), Services::default()));
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("preferences"), "Ctrl+, opens Preferences");
    assert!(h.state().session.active().is_none(), "without creating a presentation");
}

/// Ctrl+O still asks the app's open dialog on the start screen, and Alt+F opens the File tab with
/// the keyboard in its side menu. The open dialog is a mock service, not the host's picker.
#[test]
fn start_screen_opens_files_and_the_file_tab_from_the_keyboard() {
    let opens: Rc<RefCell<Vec<String>>> = Default::default();
    let log = opens.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose: &str| {
            log.borrow_mut().push(purpose.to_string());
            None
        })),
        ..Default::default()
    };
    let mut h = harness(SlideApp::new(Session::new(), services));
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run_steps(3);
    let asked = opens.borrow();
    assert_eq!(asked.len(), 1, "Ctrl+O asks the app's open dialog once");
    assert_eq!(asked[0], "open", "Ctrl+O reaches the app's open dialog");
    assert!(h.state().session.active().is_none(), "a cancelled open leaves the start screen");
    assert_eq!(page(&h), Some(Page::Home));

    let mut h = harness(SlideApp::new(Session::new(), Services::default()));
    assert_eq!(h.state().backstage.as_ref().and_then(|b| b.focus), None);
    h.key_press_modifiers(Modifiers::ALT, Key::F);
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Home), "Alt+F opens the File tab on Home");
    assert_eq!(h.state().backstage.as_ref().and_then(|b| b.focus), Some(0), "with the keyboard in the side menu");
}

/// Document commands stay off the empty start screen: no save picker, find palette, hyperlink
/// dialog, close prompt, status error or page change.
#[test]
fn start_screen_ignores_document_shortcuts() {
    let saves: Rc<RefCell<Vec<String>>> = Default::default();
    let log = saves.clone();
    let services = Services {
        pick_save: Some(Box::new(move |suggested: &str| {
            log.borrow_mut().push(suggested.to_string());
            None
        })),
        ..Default::default()
    };
    let mut h = harness(SlideApp::new(Session::new(), services));
    for (mods, key) in [(Modifiers::COMMAND, Key::S), (Modifiers::COMMAND, Key::K), (Modifiers::COMMAND, Key::F), (Modifiers::COMMAND, Key::W)] {
        h.key_press_modifiers(mods, key);
        h.run_steps(2);
        assert!(h.state().session.active().is_none(), "{key:?} did not open a presentation");
        assert!(h.state().session.documents().is_empty(), "{key:?} created no document");
        assert_eq!(page(&h), Some(Page::Home), "{key:?} left the start screen in place");
        assert!(h.state().status.is_none(), "{key:?} was ignored rather than run and refused");
        assert!(h.state().dialog.is_none(), "{key:?} opened no document dialog");
        assert!(h.state().palette.is_none(), "{key:?} opened no find palette");
    }
    assert!(saves.borrow().is_empty(), "Ctrl+S did not ask for a file");
}

/// #346: a file picked in Open that can't be read used to drop back to the start screen without
/// a word. The reason now shows over the start screen.
#[test]
fn a_file_that_cant_be_opened_says_why() {
    let dir = temp_dir("unreadable");
    let path = dir.join("Notes.pptx");
    std::fs::write(&path, b"not a presentation").unwrap();
    let picked = path.to_string_lossy().to_string();
    let services = Services { pick_open: Some(Box::new(move |_: &str| Some(picked.clone()))), ..Default::default() };
    let mut h = harness(SlideApp::new(Session::new(), services));
    h.state_mut().run("app.backstage", json!({"page": "open"})).unwrap();
    h.run_steps(2);
    h.get_by_label("Browse").click();
    h.run_steps(3);
    // The file is read in the background (#350): wait for it.
    for _ in 0..500 {
        if h.state().opening.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.run_steps(1);
    }
    h.run_steps(2);
    assert!(h.state().session.documents().is_empty());
    assert!(h.query_by_label_contains("not a presentation DeckCraft can read").is_some(), "the error is on screen");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Print previews the pages its settings make and prints through a PDF opened in the system
/// viewer.
#[test]
fn print_previews_pages_and_prints_a_pdf() {
    let dir = temp_dir("print");
    let (services, _) = saving_into(&dir);
    let mut app = SlideApp::new(Session::with_new(), services);
    for _ in 0..3 {
        app.run("slide.new", json!({})).unwrap();
    }
    app.run("slide.hide", json!({"index": 1})).unwrap();
    let mut h = harness(app);
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::Print), "Ctrl+P opens File › Print");
    assert!(h.query_by_label("1 of 3").is_some(), "hidden slides are left out");
    h.state_mut().backstage.as_mut().unwrap().print_layout = "h4";
    h.run_steps(2);
    assert!(h.query_by_label("1 of 1").is_some(), "four slides a page");
    h.state_mut().backstage.as_mut().unwrap().print_layout = "slides";
    h.state_mut().backstage.as_mut().unwrap().print_hidden = true;
    h.run_steps(2);
    assert!(h.query_by_label("1 of 4").is_some());
    h.get_by_label("Next Page").click();
    h.run_steps(2);
    assert!(h.query_by_label("2 of 4").is_some());
    {
        let bs = h.state_mut().backstage.as_mut().unwrap();
        bs.print_scope = PrintScope::Custom;
        bs.print_range = "9".into();
    }
    h.run_steps(2);
    assert!(h.query_by_label_contains("outside them").is_some(), "a bad range says why");
    h.state_mut().backstage.as_mut().unwrap().print_range = "1-2".into();
    h.run_steps(2);
    click_on_page(&h, "Print");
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
        .expect("Print emits an egui OpenUrl command");
    assert!(url.contains("deckcraft-print-"), "print preview uses its private directory: {url}");
    let path = url.strip_prefix("file://").expect("print preview URL is a file URL");
    #[cfg(windows)]
    let path = path.strip_prefix('/').unwrap_or(path);
    let printed = std::path::Path::new(path);
    assert!(printed.is_file(), "the PDF at the emitted URL was written: {url}");
    assert!(std::fs::read(printed).unwrap().starts_with(b"%PDF"));
    let _ = std::fs::remove_dir_all(printed.parent().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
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

/// Options in the File tab opens the Preferences dialog, and Cancel closes it (#782, #752).
#[test]
fn options_in_backstage_opens_preferences_and_cancel_closes_it() {
    let mut h = harness(new_app());
    h.get_by_label("File").click();
    h.run_steps(3);
    assert!(h.state().backstage_open());
    h.get_by_label("Options").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_some(), "Options opens Preferences dialog");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("preferences"));
    h.query_all_by_role_and_label(Role::Button, "Cancel").next().expect("Cancel button").click_accesskit();
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Cancel closes Preferences dialog");
    assert!(h.state().backstage_open(), "Backstage remains open");
}

/// About replaces the account entry and still opens the credits dialog.
#[test]
fn about_has_product_links_and_credits_without_account_controls() {
    let mut h = harness(new_app());
    h.get_by_label("File").click();
    h.run_steps(3);
    assert!(h.query_by_label("Account").is_none());
    click_nav(&h, "About");
    h.run_steps(3);
    assert_eq!(page(&h), Some(Page::About));
    assert!(h.query_by_label("User Information").is_none());
    assert!(h.query_by_label("Source on GitHub").is_some());
    assert!(h.query_by_label("Join our community on Discord").is_some());
    assert!(h.query_all_by_label("Appearance").next().is_some());
    click_on_page(&h, "Credits");
    h.run_steps(3);
    assert!(h.state().dialog.is_some());
    assert!(h.query_by_label("Contributors").is_some());
    assert!(h.query_by_label("Models").is_some());
}

/// At the 900-point minimum window width the About columns stack and Appearance stays on the page.
#[test]
fn about_appearance_stays_on_the_page_at_minimum_width() {
    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(900.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        new_app(),
    );
    h.state_mut().run("app.backstage", json!({"page": "about"})).unwrap();
    h.run_steps(3);
    let r = h.query_all_by_role_and_label(Role::ComboBox, "Appearance").next().expect("Appearance selector").rect();
    assert!(r.right() <= 900.0, "Appearance selector ends at {}, inside the window", r.right());
}

/// The real page heading fades/lifts, restarts on navigation, and settles with reduced motion.
#[test]
fn file_pages_fade_and_lift_and_respect_reduced_motion() {
    let enabled = Rc::new(std::cell::Cell::new(true));
    let ask = enabled.clone();
    let services = Services { animations_enabled: Some(Box::new(move || Some(ask.get()))), ..Default::default() };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.open_backstage(Page::Open);
    let ctx = egui::Context::default();
    let frame = |app: &mut SlideApp, now| {
        let title = app.backstage.as_ref().unwrap().page.label();
        let input = egui::RawInput {
            time: Some(now),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == title && t.pos.x > NAV_W => Some((t.pos.y, t.fallback_color.a())),
            _ => None,
        })
    };
    for now in [0.0, 0.02, 0.04] {
        frame(&mut app, now);
    }
    super::reset_transition(&ctx);
    let first = frame(&mut app, 0.1).unwrap();
    let middle = frame(&mut app, 0.19).unwrap();
    let last = frame(&mut app, 0.4).unwrap();
    assert!(first.0 > middle.0 && middle.0 > last.0, "heading lifts: {first:?} {middle:?} {last:?}");
    assert!(first.1 < middle.1 && middle.1 < last.1);
    assert_eq!(last.1, 255);
    app.open_backstage(Page::New);
    assert_eq!(frame(&mut app, 0.41).unwrap(), first);
    app.open_backstage(Page::Open);
    assert_eq!(frame(&mut app, 0.42).unwrap(), first);
    enabled.set(false);
    app.open_backstage(Page::New);
    assert_eq!(frame(&mut app, 0.5).unwrap(), last);
    enabled.set(true);
    assert_eq!(frame(&mut app, 0.51).unwrap(), last, "reenabling does not replay the entry");
}

/// Outgoing paint is visible without retaining the old Close control or its accessibility node.
#[test]
fn exiting_file_keeps_paint_but_cannot_close_the_presentation() {
    let mut h = harness_with_dt(new_app(), 1.0 / 60.0);
    h.run_steps(20);
    h.state_mut().open_backstage(Page::Open);
    h.step();
    assert!(h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "File")));
    h.run_steps(20);
    let old_close = h.get_by_label("Close").rect().center();
    h.state_mut().close_backstage();
    h.run_steps(3);
    assert!(
        h.output().shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Close" && t.fallback_color.a() > 0 && t.fallback_color.a() < 255)
        )
    );
    assert!(h.query_by_label("Close").is_none());
    h.event(egui::Event::PointerMoved(old_close));
    h.event(egui::Event::PointerButton { pos: old_close, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(egui::Event::PointerButton { pos: old_close, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    assert!(!h.state().backstage_open());
    assert_eq!(h.state().session.documents().len(), 1);
}

/// Optional headless captures for visual review of both themes and transition boundaries.
#[test]
#[ignore = "writes screenshots for visual review"]
fn file_transition_screenshots() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plan/ui-review");
    std::fs::create_dir_all(&output).unwrap();
    for (name, brightness) in [("light", crate::theme::Brightness::Light), ("dark", crate::theme::Brightness::Dark)] {
        let mut app = new_app();
        app.ui.brightness = brightness;
        let mut h = harness_with_dt(app, 1.0 / 60.0);
        h.run_steps(20);
        h.event(egui::Event::PointerMoved(egui::pos2(100.0, 130.0)));
        h.run_steps(20);
        h.render().unwrap().save(output.join(format!("{name}-ribbon.png"))).unwrap();
        h.state_mut().open_backstage(Page::Open);
        h.run_steps(5);
        h.render().unwrap().save(output.join(format!("{name}-entry.png"))).unwrap();
        h.run_steps(20);
        h.state_mut().open_backstage(Page::New);
        h.run_steps(5);
        h.render().unwrap().save(output.join(format!("{name}-new.png"))).unwrap();
        h.run_steps(20);
        h.state_mut().open_backstage(Page::Print);
        h.run_steps(20);
        h.render().unwrap().save(output.join(format!("{name}-print.png"))).unwrap();
        h.state_mut().close_backstage();
        h.run_steps(5);
        h.render().unwrap().save(output.join(format!("{name}-exit.png"))).unwrap();
    }
}

/// Exercise real ribbon layout: content moves/fades, only the chosen tab exposes commands.
#[test]
fn ribbon_tabs_move_and_fade_without_retaining_outgoing_controls() {
    let mut h = harness_with_dt(new_app(), 1.0 / 60.0);
    h.run_steps(20);
    h.state_mut().ui.tab = "Insert".into();
    h.step();
    let table = |h: &Harness<'_, SlideApp>| {
        h.output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Table" => Some((text.pos.x, text.fallback_color.a())),
                _ => None,
            })
            .unwrap()
    };
    let first = table(&h);
    h.run_steps(4);
    let middle = table(&h);
    h.run_steps(20);
    let last = table(&h);
    assert!(first.0 > middle.0 && middle.0 > last.0, "incoming controls slide left: {first:?} {middle:?} {last:?}");
    assert!(first.1 < middle.1 && middle.1 < last.1);
    assert_eq!(last.1, 255);
    assert!(h.query_by_label("Cut").is_none(), "outgoing Home controls have no accessibility nodes");
    h.state_mut().ui.tab = "Home".into();
    h.step();
    assert!(h.query_by_label("Table").is_none(), "the previous tab does not retain its controls");
}

#[test]
#[ignore = "writes screenshots for visual review"]
fn ribbon_tab_transition_screenshots() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plan/ui-review");
    std::fs::create_dir_all(&output).unwrap();
    for (name, brightness) in [("light", crate::theme::Brightness::Light), ("dark", crate::theme::Brightness::Dark)] {
        let mut app = new_app();
        app.ui.brightness = brightness;
        let mut h = harness_with_dt(app, 1.0 / 60.0);
        h.run_steps(20);
        h.state_mut().ui.tab = "Insert".into();
        for (phase, steps) in [("start", 1), ("middle", 4), ("settled", 20)] {
            h.run_steps(steps);
            h.render().unwrap().save(output.join(format!("{name}-ribbon-tab-{phase}.png"))).unwrap();
        }
    }
}

/// A double-click must preserve the original collapse behavior on active and inactive tabs.
#[test]
fn double_clicking_a_ribbon_tab_leaves_the_ribbon_collapsed() {
    for tab in ["Home", "Insert"] {
        let mut h = harness_with_dt(new_app(), 1.0 / 60.0);
        h.run_steps(20);
        // The title bar also has a Home button; the ribbon tab is below it.
        let pos = h.query_all_by_label(tab).find(|n| n.rect().top() > 40.0).unwrap().rect().center();
        h.hover_at(pos);
        h.step();
        for _ in 0..2 {
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
                h.step();
            }
        }
        h.run_steps(20);
        assert!(h.state().ui.ribbon_collapsed, "double-clicking {tab} should collapse the card");
        assert_eq!(h.state().ui.tab, tab);
        assert!(h.query_by_label("Cut").is_none());
        assert!(h.query_by_label("Table").is_none());
    }
}

#[test]
fn selected_sidebar_items_keep_their_outline_without_a_new_fill() {
    let ctx = egui::Context::default();
    let bs = Backstage::new(Page::Home, (1, Some(1)));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        super::nav_item(ui, Nav::Page(Page::Home), &bs, 0, &crate::theme::Tokens::light());
    });
    out.textures_delta.clear();
    assert!(!out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r)
        if r.rect.width() == NAV_W - 12.0 && r.rect.height() == super::ITEM_H - 2.0 && r.fill.a() > 0)));
}

/// A single click hides the card, keeps tabs available, and any tab brings it back.
#[test]
fn ribbon_single_click_slides_closed_and_open() {
    let mut h = harness_with_dt(new_app(), 1.0 / 60.0);
    h.run_steps(20);
    let canvas_top = |h: &Harness<'_, SlideApp>| h.state().canvas_rect.unwrap().top();
    let expanded = canvas_top(&h);
    h.query_all_by_label("Home").find(|n| n.rect().top() > 40.0).unwrap().click();
    h.step();
    assert!(h.state().ui.ribbon_collapsed);
    h.run_steps(4);
    assert!(canvas_top(&h) < expanded, "panel height shrinks while the card slides up");
    h.run_steps(20);
    assert!(h.query_by_label("Cut").is_none());
    h.query_all_by_label("Home").find(|n| n.rect().top() > 40.0).unwrap().click();
    h.step();
    assert!(!h.state().ui.ribbon_collapsed);
    h.run_steps(4);
    let entering = canvas_top(&h);
    h.run_steps(20);
    assert!(entering < canvas_top(&h), "panel height grows while the card slides down");
    h.query_all_by_label("Home").find(|n| n.rect().top() > 40.0).unwrap().click();
    h.run_steps(20);
    h.get_by_label("Insert").click();
    h.run_steps(20);
    assert_eq!(h.state().ui.tab, "Insert");
    assert!(!h.state().ui.ribbon_collapsed);
    assert!(h.query_by_label("Table").is_some());
}

#[test]
fn reduced_motion_restores_each_themes_own_animation_duration() {
    let enabled = Rc::new(std::cell::Cell::new(true));
    let ask = enabled.clone();
    let services = Services { animations_enabled: Some(Box::new(move || Some(ask.get()))), ..Default::default() };
    let mut app = SlideApp::new(Session::with_new(), services);
    let ctx = egui::Context::default();
    let frame = |app: &mut SlideApp| {
        ctx.run_ui(egui::RawInput::default(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        })
        .drop_without_applying_deltas();
    };
    frame(&mut app);
    frame(&mut app);
    ctx.style_mut_of(egui::Theme::Light, |s| s.animation_time = 0.12);
    ctx.style_mut_of(egui::Theme::Dark, |s| s.animation_time = 0.34);
    enabled.set(false);
    ctx.set_theme(egui::Theme::Light);
    frame(&mut app);
    ctx.set_theme(egui::Theme::Dark);
    frame(&mut app);
    assert_eq!(ctx.style_of(egui::Theme::Light).animation_time, 0.0);
    assert_eq!(ctx.style_of(egui::Theme::Dark).animation_time, 0.0);
    enabled.set(true);
    frame(&mut app);
    assert_eq!(ctx.style_of(egui::Theme::Light).animation_time, 0.12);
    assert_eq!(ctx.style_of(egui::Theme::Dark).animation_time, 0.34);
    ctx.set_theme(egui::Theme::Light);
    frame(&mut app);
    assert_eq!(ctx.global_style().animation_time, 0.12);
}

#[test]
#[ignore = "writes screenshots for visual review"]
fn ribbon_reveal_screenshots() {
    let _gpu = crate::gpu_lock::gpu_lock();
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plan/ui-review");
    std::fs::create_dir_all(&output).unwrap();
    for (name, brightness) in [("light", crate::theme::Brightness::Light), ("dark", crate::theme::Brightness::Dark)] {
        let mut app = new_app();
        app.ui.brightness = brightness;
        let mut h = harness_with_dt(app, 1.0 / 60.0);
        h.run_steps(20);
        h.render().unwrap().save(output.join(format!("{name}-expanded.png"))).unwrap();
        h.query_all_by_label("Home").find(|n| n.rect().top() > 40.0).unwrap().click();
        h.run_steps(4);
        h.render().unwrap().save(output.join(format!("{name}-closing.png"))).unwrap();
        h.run_steps(20);
        h.render().unwrap().save(output.join(format!("{name}-collapsed.png"))).unwrap();
        h.get_by_label("Insert").click();
        h.run_steps(4);
        h.render().unwrap().save(output.join(format!("{name}-opening.png"))).unwrap();
    }
}
