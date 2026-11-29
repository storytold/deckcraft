use std::sync::Arc;

use craft::host::ScriptedFiles;
use craft::text::ui::hyperlink::{CurrentLink, Hyperlink as UiHyperlink, LinkTarget};
use deckcraft_model::text::{Action, Hyperlink, Run, TextBody};
use deckcraft_model::{Presentation, Shape, SlideId};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use serde_json::{Value, json};

use super::{common_click, current_link_of, link_covering};
use crate::{Services, SlideApp};

fn link(action: Action, tip: &str) -> Hyperlink {
    Hyperlink { action, tooltip: tip.into(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None }
}

fn url(address: &str, tip: &str) -> Hyperlink {
    let mut h = link(Action::Url { url: address.into() }, tip);
    h.highlight_click = tip == "glow";
    h
}

fn dialog_method(h: &mut Harness<'_, SlideApp>, method: &str, params: Value) -> Result<Value, String> {
    let ctx = h.ctx.clone();
    super::control(h.state_mut(), &ctx, method, &params).unwrap()
}

fn dialog_fields(h: &Harness<'_, SlideApp>, key: &str) -> Value {
    crate::control::inspect(h.state(), &h.ctx)["dialogs"].as_array().unwrap().iter().find(|d| d["key"] == key).unwrap()["fields"].clone()
}

fn export_harness(session: deckcraft_engine::Session, files: Arc<ScriptedFiles>) -> Harness<'static, SlideApp> {
    crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(vec2(1200.0, 900.0)), |p| {
        p.host = p.host.with_files(files.clone());
    })
}

/// Header & Footer ▸ Apply without picking a format leaves a slide's existing date field in
/// its own format instead of rewriting it to the default one.
#[test]
fn header_footer_apply_keeps_an_existing_date_format() {
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("design.headerFooter", &json!({"date": true, "dateText": "", "dateFormat": "datetime4", "all": true})).unwrap();
    // A file whose document-level format is unset, as an imported deck's is when its date field is not one of the thirteen kinds.
    Arc::make_mut(&mut session.doc_mut().unwrap().doc).header_footer.date_format = String::new();
    let date_fields = |app: &SlideApp| -> Vec<String> {
        app.session
            .doc()
            .unwrap()
            .doc
            .slides
            .iter()
            .flat_map(|sl| sl.shapes.iter())
            .filter(|sh| sh.ph_type() == Some(deckcraft_model::PhType::Date))
            .flat_map(|sh| sh.text.iter())
            .flat_map(|t| t.paragraphs.iter())
            .flat_map(|p| p.runs.iter())
            .filter_map(|r| match &r.kind {
                deckcraft_model::text::RunKind::Field { field } => Some(field.clone()),
                _ => None,
            })
            .collect()
    };
<<<<<<< HEAD
    let mut harness = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(vec2(1200.0, 900.0)), |_| {});
=======
    let mut harness =
        egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1200.0, 900.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SlideApp::new(session, crate::Services::default()),
        );
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    harness.run_steps(2);
    assert_eq!(date_fields(harness.state()), vec!["datetime4".to_string()]);
    harness.state_mut().run("app.dialog", json!({"id": "headerFooter"})).unwrap();
    harness.run_steps(2);
    harness.get_by_label("Apply").click_accesskit();
    harness.run_steps(3);
    assert_eq!(date_fields(harness.state()), vec!["datetime4".to_string()], "the dialog left the field's format alone");
}

/// A reversed slide range refuses export inline; a repaired range writes a once-playing GIF.
#[test]
fn export_dialog_writes_an_animated_gif() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
<<<<<<< HEAD
    let mut h = export_harness(session, files.clone());
    h.run_steps(2);
    h.state_mut().run("app.exportDialog", json!({})).unwrap();
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "fmt", "value": "gif"})).unwrap();
    let before = dialog_fields(&h, "export")["gifTo"].clone();
    assert!(dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "gifTo", "value": 9})).is_err());
    assert_eq!(dialog_fields(&h, "export")["gifTo"], before, "a refused field leaves its value alone");
    // Endpoints are inclusive and one-based: 2..1 refuses, while 1..2 exports both slides.
    for (field, value) in [("gifLoop", json!(false)), ("gifFrom", json!(2)), ("gifTo", json!(1))] {
        dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": field, "value": value})).unwrap();
    }
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"})).unwrap();
    h.run_steps(4);
    assert!(super::open_keys(&h.ctx).iter().any(|key| key == "export"));
    assert!(h.query_by_label_contains("Slides:").is_some(), "the form shows the range refusal");
    assert!(files.written().is_empty());
    for (field, value) in [("gifFrom", 1), ("gifTo", 2)] {
        dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": field, "value": value})).unwrap();
    }
    h.run_steps(2);
    assert!(h.query_by_label_contains("Slides:").is_none(), "editing clears the inline refusal");
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"})).unwrap();
    h.run_steps(6);
    assert!(super::open_keys(&h.ctx).is_empty(), "the dialog closes after exporting");
    let written = files.written();
    assert_eq!(written.len(), 1);
    let path = &written[0];
    assert_eq!(path.extension().unwrap(), "gif");
    let bytes = files.file(path).unwrap();
=======
    let mut harness =
        egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1200.0, 900.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SlideApp::new(session, services),
        );
    harness.run_steps(2);
    harness.state_mut().run("app.exportDialog", json!({})).unwrap();
    harness.run_steps(2);
    harness.get_by_label("Animated GIF (.gif)").click_accesskit();
    harness.run_steps(2);
    assert_eq!(harness.state().dialog.as_ref().and_then(|d| d.fields.get("fmt")).map(String::as_str), Some("gif"));
    harness.get_by_label("Seconds per slide:");
    harness.get_by_label("Loop forever").click_accesskit();
    harness.run_steps(2);
    // A range outside the deck keeps the dialog open with a message, and nothing is written.
    harness.state_mut().dialog.as_mut().unwrap().fields.insert("gifTo".into(), "9".into());
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert!(harness.state().dialog.is_some());
    assert!(harness.state().status.as_ref().is_some_and(|(m, _)| m.contains("Slides")), "{:?}", harness.state().status);
    assert!(!path.exists());
    harness.state_mut().dialog.as_mut().unwrap().fields.insert("gifTo".into(), "2".into());
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none(), "the dialog closes after exporting");
    assert!(suggested.borrow().ends_with(".gif"), "{}", suggested.borrow());
    let bytes = std::fs::read(&path).unwrap();
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    assert!(bytes.starts_with(b"GIF89a"));
    assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 960, "medium by default");
    assert!(!bytes.windows(11).any(|w| w == b"NETSCAPE2.0"), "Loop forever unticked: plays once");
}

/// The transparent PNG option omits the slide background from the exported pixels.
#[test]
fn export_dialog_writes_a_png_with_a_transparent_background() {
<<<<<<< HEAD
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut h = export_harness(deckcraft_engine::Session::with_new(), files.clone());
    h.run_steps(2);
    h.state_mut().run("app.exportDialog", json!({})).unwrap();
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "fmt", "value": "png"})).unwrap();
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "pngTransparent", "value": true})).unwrap();
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"})).unwrap();
    h.run_steps(6);
    assert!(super::open_keys(&h.ctx).is_empty(), "the dialog closes after exporting");
    let written = files.written();
    assert_eq!(written.len(), 1);
    let img = deckcraft_render::decode_image(&files.file(&written[0]).unwrap()).unwrap();
=======
    use egui::vec2;
    use egui_kittest::kittest::Queryable as _;
    use serde_json::json;

    use crate::SlideApp;
    let dir = std::env::temp_dir().join(format!("deckcraft-ui-png-clear-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("slide.png");
    let picked = path.to_string_lossy().to_string();
    let services = crate::Services { pick_save: Some(Box::new(move |_: &str| Some(picked.clone()))), ..Default::default() };
    let mut harness =
        egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1200.0, 900.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SlideApp::new(deckcraft_engine::Session::with_new(), services),
        );
    harness.run_steps(2);
    harness.state_mut().run("app.exportDialog", json!({})).unwrap();
    harness.run_steps(2);
    assert!(harness.query_by_label("Transparent background").is_none(), "PDF has no transparent background");
    harness.get_by_label("JPEG image (current slide)").click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label("Transparent background").is_none(), "nor has JPEG");
    harness.get_by_label("PNG images (current slide)").click_accesskit();
    harness.run_steps(2);
    harness.get_by_label("Transparent background").click_accesskit();
    harness.run_steps(2);
    assert_eq!(harness.state().dialog.as_ref().and_then(|d| d.fields.get("pngTransparent")).map(String::as_str), Some("true"));
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none(), "the dialog closes after exporting");
    let img = deckcraft_render::decode_image(&std::fs::read(&path).unwrap()).unwrap();
>>>>>>> b6dd921b46498082f4f451673ff694ee83413c08
    assert_eq!(img.get_pixel(2, 2).0[3], 0, "the background is left out");
}

#[test]
fn a_text_span_reports_the_link_it_covers() {
    let mut body = TextBody::from_text("Hello world");
    body.paragraphs[0].runs.clear();
    body.paragraphs[0].runs.push(Run::new("Hello "));
    let mut world = Run::new("world");
    let address = "https://example.org";
    let tip = "tip";
    world.props.link = Some(url(address, tip));
    body.paragraphs[0].runs.push(world);
    let slides = [SlideId(1)];

    assert_eq!(link_covering(&body, (0, 6), (0, 6), &slides), CurrentLink::None, "a caret inserts; it does not edit the run beside it");
    assert_eq!(link_covering(&body, (0, 6), (0, 11), &slides), CurrentLink::One(UiHyperlink::new(LinkTarget::Url(address.into())).tooltip(tip)),);
    assert_eq!(link_covering(&body, (0, 0), (0, 11), &slides), CurrentLink::Mixed);

    let unlinked = Shape::default();
    let linked = Shape { click: Some(url(address, tip)), ..Default::default() };
    let other = Shape { click: Some(url(address, "other")), ..Default::default() };
    let clicks = |shapes: &[&Shape]| shapes.iter().map(|shape| shape.click.clone()).collect::<Vec<_>>();
    assert_eq!(common_click(clicks(&[&unlinked, &unlinked]), &slides), CurrentLink::None);
    assert_eq!(common_click(clicks(&[&linked]), &slides), CurrentLink::One(UiHyperlink::new(LinkTarget::Url(address.into())).tooltip(tip)));
    assert_eq!(common_click(clicks(&[&linked, &other]), &slides), CurrentLink::Mixed);
    assert_eq!(common_click(clicks(&[]), &slides), CurrentLink::None);
}

#[test]
fn the_open_dialog_reads_the_caret_word_and_the_shape_click() {
    let address = "https://example.org";
    let tip = "tip";
    let mut doc = Presentation::default();
    let shape_id = {
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let mut body = TextBody::from_text("Hello world");
        body.paragraphs[0].runs.clear();
        body.paragraphs[0].runs.push(Run::new("Hello "));
        let mut world = Run::new("world");
        world.props.link = Some(url(address, tip));
        body.paragraphs[0].runs.push(world);
        slide.shapes[0].text = Some(body);
        slide.shapes[0].id
    };
    let mut st = deckcraft_engine::DocState::new(doc, None, "t".into());
    st.selection.text = Some(deckcraft_engine::TextSel { shape: shape_id, anchor: (0, 8), caret: (0, 8), ..Default::default() });
    assert_eq!(current_link_of(Some(&st)), CurrentLink::One(UiHyperlink::new(LinkTarget::Url(address.into())).tooltip(tip)));

    st.selection.text = None;
    st.selection.shapes = vec![shape_id];
    let shape_address = "https://shape.example";
    let shape_tip = "shape tip";
    {
        let doc = Arc::make_mut(&mut st.doc);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        let shape = slide.shapes.iter_mut().find(|sh| sh.id == shape_id).unwrap();
        let mut click = url(shape_address, shape_tip);
        click.highlight_click = true;
        shape.click = Some(click);
    }
    let mut expected = UiHyperlink::new(LinkTarget::Url(shape_address.into())).tooltip(shape_tip);
    expected.highlight_click = true;
    assert_eq!(current_link_of(Some(&st)), CurrentLink::One(expected));

    st.selection.text = Some(deckcraft_engine::TextSel { shape: shape_id, anchor: (0, 11), caret: (0, 11), ..Default::default() });
    assert_eq!(current_link_of(Some(&st)), CurrentLink::None, "a caret at the end of the word inserts a new link");
    st.selection.text = None;
    for action in [Action::NextSlide, Action::Slide { slide: SlideId(99) }] {
        let doc = Arc::make_mut(&mut st.doc);
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.iter_mut().find(|sh| sh.id == shape_id).unwrap().click = Some(link(action, tip));
        assert_eq!(current_link_of(Some(&st)), CurrentLink::Other, "an unsupported target is not retargeted to the first slide");
    }

    let mut session = deckcraft_engine::Session::new();
    session.add_document(st);
    session.execute("slide.new", &json!({})).unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let st = session.active_mut().unwrap();
    st.selection.slide = 0;
    st.selection.slides = vec![st.doc.slides[0].id];
    st.selection.shapes = vec![shape_id];
    let third = st.doc.slides[2].id;
    let mut h = crate::test_harness::harness(session, Services::default());
    // The sole Slide Titles group has places 0, 1, 2; Top and its heading consume no place index.
    for (action, mode, field, value) in [
        (Action::Url { url: shape_address.into() }, "url", "url", json!(shape_address)),
        (Action::Slide { slide: third }, "place", "place", json!(2)),
    ] {
        {
            let st = h.state_mut().session.active_mut().unwrap();
            let doc = Arc::make_mut(&mut st.doc);
            let slide = Arc::make_mut(&mut doc.slides[0]);
            slide.shapes.iter_mut().find(|sh| sh.id == shape_id).unwrap().click = Some(link(action, shape_tip));
        }
        h.state_mut().open_dialog("hyperlink", Value::Null);
        h.run_steps(3);
        let fields = dialog_fields(&h, "hyperlink");
        assert_eq!(fields["mode"], mode);
        assert_eq!(fields[field], value);
        dialog_method(&mut h, "ui.dialog.cancel", json!({"dialog": "top"})).unwrap();
        h.run_steps(3);
        assert!(super::open_keys(&h.ctx).is_empty());
    }
}
