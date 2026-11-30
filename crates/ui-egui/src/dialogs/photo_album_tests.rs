//! Photo Album dialog: the Insert ribbon opens it, and Create inserts the pictures in one step.

use deckcraft_engine::Session;
use deckcraft_model::ShapeKind;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::{Services, SlideApp};

/// 8×8 red PNG.
fn png() -> Vec<u8> {
    vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73, 68,
        65, 84, 120, 156, 99, 184, 163, 161, 129, 21, 49, 12, 45, 9, 0, 123, 123, 75, 1, 251, 162, 81, 240, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ]
}

fn harness(app: SlideApp) -> Harness<'static, SlideApp> {
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1600.0, 1200.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    h
}

fn slides(h: &Harness<'_, SlideApp>) -> usize {
    h.state().session.active().map(|d| d.doc.slides.len()).unwrap_or(0)
}

#[test]
fn insert_ribbon_opens_the_dialog_without_editing() {
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.tab = "Insert".into();
    let mut h = harness(app);
    h.get_by_label("Photo Album…").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("photoAlbum"));
    assert_eq!(slides(&h), 1);
    assert!(h.state().session.active().unwrap().history.undo.is_empty());
}

#[test]
fn create_inserts_the_album_in_one_step() {
    let bytes = png();
    let services = Services {
        pick_open: Some(Box::new(|_| Some("/tmp/cat.png".into()))),
        read: Some(Box::new(move |_| Ok(bytes.clone()))),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(2);
    assert!(h.query_by_label("cat.png").is_some(), "the chosen file is listed");
    h.get_by_label("New Text Box").click();
    h.run_steps(2);
    assert!(h.query_by_label("Text: Text Box").is_some());
    h.get_by_label("Create").click();
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Create closes the dialog");
    assert_eq!(slides(&h), 3);
    let st = h.state().session.active().unwrap();
    assert_eq!(st.history.undo.len(), 1);
    assert_eq!(st.history.undo[0].label, "Photo Album…");
    let pics: Vec<_> = st.doc.slides[1].shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).collect();
    assert_eq!(pics.len(), 1);
    assert_eq!(pics[0].line.as_ref().and_then(|l| l.width), Some(1.5));
    let text: Vec<_> = st.doc.slides[2].shapes.iter().filter(|sh| sh.text_box).filter_map(|sh| sh.text.as_ref().map(|t| t.text())).collect();
    assert_eq!(text, ["Text Box"]);
}

fn album_names(h: &Harness<'_, SlideApp>) -> Vec<String> {
    let d = h.state().dialog.as_ref().expect("dialog open");
    let items: Vec<serde_json::Value> = serde_json::from_str(d.fields.get("items").map(String::as_str).unwrap_or("[]")).expect("items");
    items.iter().filter_map(|v| v.get("name").and_then(serde_json::Value::as_str).map(str::to_string)).collect()
}

/// One Add Pictures… takes every file chosen in the picker, in order, and selects the last.
#[test]
fn add_pictures_takes_several_files_at_once() {
    let bytes = png();
    let services = Services {
        pick_open_many: Some(Box::new(|_| vec!["/tmp/a.png".into(), "/tmp/b.png".into(), "/tmp/c.png".into()])),
        read: Some(Box::new(move |_| Ok(bytes.clone()))),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(2);
    assert_eq!(album_names(&h), ["a.png", "b.png", "c.png"]);
    let d = h.state().dialog.as_ref().expect("dialog open");
    assert_eq!(d.fields.get("sel").map(String::as_str), Some("2"), "the last added picture is selected");
}

/// Pictures that together pass the engine's size budget are left out in the dialog, so Create
/// does not fail on the whole album; a smaller file after them still goes in.
#[test]
fn add_pictures_keeps_the_album_within_the_size_budget() {
    const BUDGET: usize = 64 * 1024 * 1024;
    let big_len = 15 * 1024 * 1024;
    let big = vec![0u8; big_len];
    let small = png();
    let small_len = small.len();
    let mut chosen: Vec<String> = (0..6).map(|i| format!("/tmp/big{i}.jpg")).collect();
    chosen.push("/tmp/small.png".into());
    let picked = chosen.clone();
    let services = Services {
        pick_open_many: Some(Box::new(move |_| picked.clone())),
        read: Some(Box::new(move |p| Ok(if p.ends_with("small.png") { small.clone() } else { big.clone() }))),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(2);
    let names = album_names(&h);
    let used: usize = names.iter().map(|n| if n == "small.png" { small_len } else { big_len }).sum();
    assert!(used <= BUDGET, "the album stays within the budget: {names:?}");
    assert!(BUDGET - used < big_len, "every big picture that fits is added: {names:?}");
    let order: Vec<usize> = names.iter().filter_map(|n| chosen.iter().position(|p| p.ends_with(n.as_str()))).collect();
    assert!(order.len() == names.len() && order.windows(2).all(|w| w[0] < w[1]), "picker order is kept: {names:?}");
    assert!(names.iter().any(|n| n == "small.png"), "a smaller picture after the left-out ones still goes in");
    let status = h.state().status.as_ref().map(|s| s.0.as_str()).unwrap_or("");
    assert!(status.contains("MB") && status.contains("not added"), "{status}");
}

/// Files past the size budget are left out by their size on disk without being read, so a large
/// selection does not stall the window reading pictures it then drops.
#[test]
fn add_pictures_does_not_read_files_past_the_size_budget() {
    let dir = std::env::temp_dir().join(format!("deckcraft-album-budget-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let mut paths: Vec<String> = Vec::new();
    for i in 0..12 {
        let p = dir.join(format!("big{i}.jpg"));
        // Sparse: the size is reported without writing the data.
        std::fs::File::create(&p).and_then(|f| f.set_len(15 * 1024 * 1024)).expect("sparse file");
        paths.push(p.to_string_lossy().into_owned());
    }
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = reads.clone();
    let chosen = paths.clone();
    let services = Services {
        pick_open_many: Some(Box::new(move |_| chosen.clone())),
        read: Some(Box::new(move |p| {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::fs::metadata(p).map(|m| vec![0u8; m.len() as usize]).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(2);
    let added = album_names(&h).len();
    let read = reads.load(std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(added > 0 && added < paths.len(), "some pictures fit and some don't: {added}");
    assert_eq!(read, added, "only the pictures that fit are read");
}

/// Choosing more files than the album has room for keeps the ones that fit and says how many
/// were left out; a file that can't be read is skipped without losing the others.
#[test]
fn add_pictures_stops_at_the_album_limit_and_reports_the_rest() {
    let bytes = png();
    let services = Services {
        pick_open_many: Some(Box::new(|_| {
            let mut paths: Vec<String> = (0..50).map(|i| format!("/tmp/p{i}.png")).collect();
            paths.insert(1, "/tmp/broken.png".into());
            paths
        })),
        read: Some(Box::new(move |p| if p.ends_with("broken.png") { Err("unreadable".into()) } else { Ok(bytes.clone()) })),
        ..Default::default()
    };
    let mut app = SlideApp::new(Session::with_new(), services);
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(2);
    let names = album_names(&h);
    assert_eq!(names.len(), 48);
    assert!(!names.iter().any(|n| n == "broken.png"));
    let status = h.state().status.as_ref().map(|s| s.0.as_str()).unwrap_or("");
    assert!(status.contains("not added"), "{status}");
    assert!(h.query_by_label("Not all pictures were added").is_some(), "the dialog itself says pictures were left out");
}

/// Updating photo-album data reflows the already-open album without requiring it to be
/// reopened.
#[test]
fn update_reflows_the_open_album() {
    let data = deckcraft_engine::cmd::base64_encode(&png());
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.run("insert.photoAlbum", json!({"pictures": [{"name": "hill.png", "data": data}, {"name": "lake.png", "data": data}], "layout": "1"}))
        .expect("create");
    assert_eq!(slides_of(&app), 3);
    app.run("insert.photoAlbumEdit", json!({})).expect("edit");
    let mut h = harness(app);
    assert!(h.query_by_label("hill.png").is_some(), "the album's pictures are listed");
    assert!(h.query_by_label("Update").is_some());
    h.get_by_label("ALL pictures black and white").click();
    h.run_steps(2);
    let layout = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Picture layout");
    assert_eq!(layout.value().as_deref(), Some("1 picture"));
    layout.click();
    h.run_steps(2);
    h.get_by_label("2 pictures").click();
    h.run_steps(2);
    h.get_by_label("Update").click();
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Update closes the dialog");
    assert_eq!(slides(&h), 2);
    let st = h.state().session.active().unwrap();
    assert_eq!(st.history.undo.last().map(|u| u.label.as_str()), Some("Edit Photo Album…"));
    let pics: Vec<_> = st.doc.slides[1].shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).collect();
    assert_eq!(pics.len(), 2);
    match &pics[0].kind {
        ShapeKind::Picture { fill } => assert!(fill.adjust.grayscale),
        _ => panic!("picture"),
    }
}

fn slides_of(app: &SlideApp) -> usize {
    app.session.active().map(|d| d.doc.slides.len()).unwrap_or(0)
}

#[test]
fn create_with_nothing_keeps_the_dialog() {
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.run("insert.photoAlbum", json!({})).expect("open");
    let mut h = harness(app);
    h.get_by_label("Create").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("photoAlbum"));
    assert_eq!(slides(&h), 1);
    let status = h.state().status.as_ref().map(|s| s.0.as_str()).unwrap_or("");
    assert!(status.contains("picture") || status.contains("text"), "{status}");
}
