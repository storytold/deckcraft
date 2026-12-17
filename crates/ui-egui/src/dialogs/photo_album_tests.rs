//! Album creation, reflow and cancellation use the hosted form and the installed file service.

use std::sync::Arc;

use craft::host::{PickRequest, Picked, ScriptedFiles};
use deckcraft_engine::Session;
use deckcraft_model::ShapeKind;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use crate::test_harness::harness_with;
use crate::{Services, SlideApp};

/// 8×8 red PNG.
fn png() -> Vec<u8> {
    vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73, 68,
        65, 84, 120, 156, 99, 184, 163, 161, 129, 21, 49, 12, 45, 9, 0, 123, 123, 75, 1, 251, 162, 81, 240, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ]
}

fn slides(h: &Harness<'_, SlideApp>) -> usize {
    h.state().session.active().map(|d| d.doc.slides.len()).unwrap_or(0)
}

fn slides_of(app: &SlideApp) -> usize {
    app.session.active().map(|d| d.doc.slides.len()).unwrap_or(0)
}

fn fields(h: &Harness<'_, SlideApp>) -> Value {
    super::inspect(&h.ctx).as_array().unwrap().iter().find(|dialog| dialog["key"] == "photoAlbum").unwrap()["fields"].clone()
}

fn control(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap().unwrap();
}

#[test]
fn create_inserts_the_album_in_one_step() {
    let path = "/tmp/cat.png";
    let files = Arc::new(ScriptedFiles::answering([Picked::Paths(vec![path.into()])]).with_file(path, png()));
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1200.0)).with_step_dt(1.0 / 60.0),
        |p| p.host = p.host.with_files(files.clone()),
    );
    // egui Context::run_ui reruns after request_discard and gives events only to the first pass.
    h.ctx.on_end_pass(
        "album second pass",
        Arc::new(|ui| {
            let ctx = ui.ctx();
            if ctx.current_pass_index() == 0 {
                ctx.request_discard("exercise the album action and answer pump twice in one frame");
            }
        }),
    );
    let before = slides(&h);
    let undo_before = h.state().session.active().unwrap().history.undo.len();
    h.state_mut().run("insert.photoAlbum", json!({})).expect("open");
    h.run_steps(3);
    h.get_by_label("Add Pictures…").click();
    h.run_steps(3);
    assert_eq!(files.requests(), [PickRequest::open_many("picture")]);
    let mut items = fields(&h)["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["data"], deckcraft_engine::cmd::base64_encode(&png()));
    let text = "Text Box";
    items.push(json!({"text": text}));
    control(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "items", "value": items}));
    control(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(4);
    assert!(super::open_keys(&h.ctx).is_empty());
    assert_eq!(slides(&h), before + items.len());
    let st = h.state().session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo_before + 1);
    let pics: Vec<_> = st.doc.slides[before].shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).collect();
    assert_eq!(pics.len(), 1);
    assert_eq!(pics[0].line.as_ref().and_then(|l| l.width), Some(1.5));
    let texts: Vec<_> =
        st.doc.slides[before + 1].shapes.iter().filter(|sh| sh.text_box).filter_map(|sh| sh.text.as_ref().map(|t| t.text())).collect();
    assert_eq!(texts, [text]);
}

/// Automation may set the items as JSON text, as production's field held them: the list shows them and OK inserts them.
#[test]
fn items_set_as_json_text_list_and_insert() {
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1200.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    let before = slides(&h);
    h.state_mut().run("insert.photoAlbum", json!({})).expect("open");
    h.run_steps(3);
    control(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "items", "value": "[{\"text\":\"Hello\"}]"}));
    h.run_steps(3);
    assert!(h.query_by_label("The picture list is invalid").is_none(), "the list takes the items");
    control(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(4);
    assert!(slides(&h) > before, "the album went in");
}

#[test]
fn update_reflows_the_open_album() {
    let data = deckcraft_engine::cmd::base64_encode(&png());
    let pictures = json!([{"name": "hill.png", "data": data}, {"name": "lake.png", "data": data}]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1200.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    let before = slides_of(h.state());
    h.state_mut().run("insert.photoAlbum", json!({"pictures": pictures, "layout": "1"})).expect("create");
    let expanded = slides(&h);
    let undo_before = h.state().session.active().unwrap().history.undo.len();
    h.state_mut().run("insert.photoAlbumEdit", json!({})).expect("edit");
    h.run_steps(3);
    let seed = fields(&h);
    assert_eq!(seed["items"].as_array().unwrap().len(), pictures.as_array().unwrap().len());
    for (item, original) in seed["items"].as_array().unwrap().iter().zip(pictures.as_array().unwrap()) {
        assert_eq!(item["name"], original["name"]);
        assert_eq!(item["data"], original["data"]);
    }
    control(
        &mut h,
        "ui.dialog.set",
        json!({"dialog": "top", "fields": [
            {"field": "grayscale", "value": true}, {"field": "layout", "value": "2"},
        ]}),
    );
    control(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(4);
    assert!(super::open_keys(&h.ctx).is_empty());
    assert!(slides(&h) < expanded);
    assert_eq!(slides(&h), before + 1);
    let st = h.state().session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo_before + 1);
    let pics: Vec<_> = st.doc.slides[before].shapes.iter().filter(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).collect();
    assert_eq!(pics.len(), pictures.as_array().unwrap().len());
    match &pics[0].kind {
        ShapeKind::Picture { fill, .. } => assert!(fill.adjust.grayscale),
        _ => panic!("picture"),
    }
    h.state_mut().run("edit.undo", json!({})).expect("undo the reflow");
    assert_eq!(slides(&h), expanded, "the last undo restores the original album");
}

/// The bug this prevents: Update on an album made before albums had ids (a run of slides named Photo Album) inserted a
/// second album and left the first in place.
#[test]
fn update_reflows_an_album_without_an_id() {
    let data = deckcraft_engine::cmd::base64_encode(&png());
    let pictures = json!([{"name": "hill.png", "data": data}, {"name": "lake.png", "data": data}]);
    let mut h = harness_with(
        Session::with_new(),
        Services::default(),
        Harness::builder().with_size(egui::vec2(1600.0, 1200.0)).with_step_dt(1.0 / 60.0),
        |_| {},
    );
    h.state_mut().run("insert.photoAlbum", json!({"pictures": pictures, "layout": "1"})).expect("create");
    h.state_mut()
        .session
        .edit(|doc, _| {
            for slide in &mut doc.slides {
                std::sync::Arc::make_mut(slide).raw_ext = None;
            }
            Ok(())
        })
        .unwrap();
    let expanded = slides(&h);
    h.state_mut().run("insert.photoAlbumEdit", json!({})).expect("edit");
    h.run_steps(3);
    control(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "layout", "value": "2"}));
    control(&mut h, "ui.dialog.confirm", json!({"dialog": "top"}));
    h.run_steps(4);
    assert!(super::open_keys(&h.ctx).is_empty(), "status {:?}", h.state().status);
    assert!(slides(&h) < expanded, "the album reflowed in place");
}

#[test]
fn a_pick_left_open_by_a_closed_album_does_not_reach_the_next_album() {
    for queued_before_cancel in [false, true] {
        let files = Arc::new(ScriptedFiles::held());
        let mut h = harness_with(
            Session::with_new(),
            Services::default(),
            Harness::builder().with_size(egui::vec2(1600.0, 1200.0)).with_step_dt(1.0 / 60.0),
            |p| p.host = p.host.with_files(files.clone()),
        );
        h.state_mut().open_dialog("photoAlbum", json!({}));
        h.run_steps(3);
        h.get_by_label("Add Pictures…").click();
        h.run_steps(2);
        let answer = Picked::Contents(vec![("stale.png".into(), png())]);
        if queued_before_cancel {
            files.answer(answer.clone());
        }
        control(&mut h, "ui.dialog.cancel", json!({"dialog": "top"}));
        h.run_steps(3);
        assert!(files.answer(answer).is_none(), "closing the album forgets its outstanding picker");
        let requests = files.requests();
        h.state_mut().open_dialog("photoAlbum", json!({}));
        h.run_steps(3);
        assert!(fields(&h)["items"].as_array().unwrap().is_empty());
        assert_eq!(files.requests(), requests, "reopening an album does not ask for another file");
    }
}

/// A master renamed after a built-in theme opens the album form on the theme it is in, so leaving that
/// choice asks for no other.
#[test]
fn a_master_renamed_after_a_theme_opens_the_form_on_the_theme_it_is_in() {
    let mut s = Session::with_new();
    s.execute("master.rename", &json!({"name": "Harbor"})).unwrap();
    let mut h = crate::test_harness::harness(s, Services::default());
    h.run_steps(2);
    h.state_mut().run("insert.photoAlbum", json!({})).expect("open");
    h.run_steps(3);
    assert_eq!((fields(&h)["theme"].clone(), fields(&h)["themeWas"].clone()), (json!("DeckCraft"), json!("DeckCraft")));
}
