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
    let mut harness = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(vec2(1200.0, 900.0)), |_| {});
    harness.run_steps(2);
    assert_eq!(date_fields(harness.state()), vec!["datetime4".to_string()]);
    harness.state_mut().run("app.dialog", json!({"id": "headerFooter"})).unwrap();
    harness.run_steps(2);
    harness.get_by_label("Apply").click_accesskit();
    harness.run_steps(3);
    assert_eq!(date_fields(harness.state()), vec!["datetime4".to_string()], "the dialog left the field's format alone");
}

/// The deck's own date format is the one Header & Footer shows, also where the deck's language has no
/// names for it (it is listed in English then).
#[test]
fn header_footer_shows_the_decks_format_in_a_language_without_month_names() {
    let mut session = deckcraft_engine::Session::with_new();
    session
        .edit(|doc, _| {
            doc.header_footer.date_format = "datetime2".into();
            let mut text = deckcraft_model::TextBody::from_text("Titre");
            text.paragraphs[0].runs[0].props.lang = Some("fr-FR".into());
            Arc::make_mut(&mut doc.slides[0]).shapes[0].text = Some(text);
            Ok(())
        })
        .unwrap();
    let mut harness = crate::test_harness::harness_with(session, Services::default(), Harness::builder().with_size(vec2(1200.0, 900.0)), |_| {});
    harness.run_steps(2);
    harness.state_mut().run("app.dialog", json!({"id": "headerFooter"})).unwrap();
    harness.run_steps(2);
    dialog_method(&mut harness, "ui.dialog.set", json!({"dialog": "top", "field": "date", "value": true})).unwrap();
    // The form takes only a format it lists.
    dialog_method(&mut harness, "ui.dialog.set", json!({"dialog": "top", "field": "dateFormat", "value": "datetime1"})).unwrap();
    dialog_method(&mut harness, "ui.dialog.set", json!({"dialog": "top", "field": "dateFormat", "value": "datetime2"})).unwrap();
    assert_eq!(dialog_fields(&harness, "headerFooter")["dateFormat"], "datetime2");
    // So is any other format the command would write in English.
    dialog_method(&mut harness, "ui.dialog.set", json!({"dialog": "top", "field": "dateFormat", "value": "datetime4"})).unwrap();
    assert_eq!(dialog_fields(&harness, "headerFooter")["dateFormat"], "datetime4");
}

/// A reversed slide range refuses export inline; a repaired range writes a once-playing GIF.
#[test]
fn export_dialog_writes_an_animated_gif() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut session = deckcraft_engine::Session::with_new();
    session.execute("slide.new", &json!({})).unwrap();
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
    assert!(bytes.starts_with(b"GIF89a"));
    assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 960, "medium by default");
    assert!(!bytes.windows(11).any(|w| w == b"NETSCAPE2.0"), "Loop forever unticked: plays once");
}

#[test]
fn export_dialog_uses_the_selected_pdf_resolution() {
    let mut widths = Vec::new();
    for smaller in [false, true] {
        let files = Arc::new(ScriptedFiles::new().saving_suggested());
        let mut session = deckcraft_engine::Session::with_new();
        session.execute("design.slideSize", &json!({"w": 144, "h": 72, "scale": "none"})).unwrap();
        session.execute("slide.layout", &json!({"layout": "blank"})).unwrap();
        session.execute("insert.textBox", &json!({"rect": [12, 12, 100, 22], "text": "Small text"})).unwrap();
        let mut h = export_harness(session, files.clone());
        h.run_steps(2);
        h.state_mut().run("app.exportDialog", json!({})).unwrap();
        h.run_steps(2);
        assert_eq!(dialog_fields(&h, "export")["smallerPdf"].as_bool(), Some(false), "the option exists and is unticked by default");
        if smaller {
            dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "smallerPdf", "value": true})).unwrap();
        }
        dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"})).unwrap();
        h.run_steps(6);
        let written = files.written();
        assert_eq!(written.len(), 1);
        let bytes = files.file(&written[0]).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        widths.push(crate::test_harness::widest_pdf_image(&bytes).expect("the page is rasterized"));
        assert!(bytes.windows(6).any(|part| part == b"/SMask"), "the rasterized text still composites over the backdrop");
        assert!(bytes.windows(10).any(|part| part == b"/ToUnicode"), "the PDF still carries selectable text");
    }
    let [default, smaller] = widths[..] else { panic!("one export per setting") };
    assert!(smaller < default, "the smaller PDF rasterizes at a lower resolution");
    assert_eq!(smaller * 4, default * 3, "150 DPI is three quarters of the default 200 DPI");
}

/// The transparent PNG option omits the slide background from the exported pixels.
#[test]
fn export_dialog_writes_a_png_with_a_transparent_background() {
    let files = Arc::new(ScriptedFiles::new().saving_suggested());
    let mut h = export_harness(deckcraft_engine::Session::with_new(), files.clone());
    h.run_steps(2);
    h.state_mut().run("app.exportDialog", json!({})).unwrap();
    h.run_steps(2);
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "fmt", "value": "png"})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label_contains("Smaller PDF").is_none(), "the PDF option is hidden for PNG");
    dialog_method(&mut h, "ui.dialog.set", json!({"dialog": "top", "field": "pngTransparent", "value": true})).unwrap();
    dialog_method(&mut h, "ui.dialog.confirm", json!({"dialog": "top"})).unwrap();
    h.run_steps(6);
    assert!(super::open_keys(&h.ctx).is_empty(), "the dialog closes after exporting");
    let written = files.written();
    assert_eq!(written.len(), 1);
    let img = deckcraft_render::decode_image(&files.file(&written[0]).unwrap()).unwrap();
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
