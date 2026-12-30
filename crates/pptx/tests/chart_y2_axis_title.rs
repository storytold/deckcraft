//! Secondary right Y-axis title (`<c:valAx><c:axPos val="r"/><c:title>`) is imported from PPTX
//! chart XML and preserved across round-trips (#3320).

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn combo_pptx() -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut chart = Chart::sample(ChartType::Combo);
    if let Some(last) = chart.series.last_mut() {
        last.secondary_axis = true;
    }
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Combo Chart".into(),
        xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)),
        kind: ShapeKind::Chart(Box::new(chart)),
        ..Default::default()
    };
    slide.shapes.push(shape);
    p.slides.push(Arc::new(slide));
    deckcraft_pptx::export(&p).expect("export")
}

fn patch_chart_xml(bytes: &[u8], f: impl Fn(&str) -> String) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).expect("entry");
        let name = entry.name().to_string();
        let mut data = vec![];
        entry.read_to_end(&mut data).expect("read");
        if name.starts_with("ppt/charts/chart") && name.ends_with(".xml") && !name.contains("_rels") {
            let xml = String::from_utf8(data).expect("chart xml");
            data = f(&xml).into_bytes();
        }
        out.start_file(&name, opts).expect("start");
        out.write_all(&data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

fn chart_of(p: &Presentation) -> &Chart {
    let s = p.slides.first().expect("slide");
    for sh in &s.shapes {
        if let ShapeKind::Chart(c) = &sh.kind {
            return c;
        }
    }
    panic!("no chart in the deck");
}

#[test]
fn secondary_y_axis_title_imports_and_round_trips() {
    let title = r#"<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Margin (%)</a:t></a:r></a:p></c:rich></c:tx></c:title>"#;
    let sec_ax = format!(r#"<c:valAx><c:axId val="404"/><c:scaling/><c:delete val="0"/><c:axPos val="r"/>{title}<c:crossAx val="1"/></c:valAx>"#);
    let patched = patch_chart_xml(&combo_pptx(), |xml| {
        if xml.contains(r#"<c:axPos val="r"/>"#) {
            xml.replacen(r#"<c:axPos val="r"/>"#, &format!(r#"<c:axPos val="r"/>{title}"#), 1)
        } else {
            xml.replacen("</c:plotArea>", &format!("{sec_ax}</c:plotArea>"), 1)
        }
    });
    let imported = deckcraft_pptx::import(&patched).expect("import");
    assert_eq!(chart_of(&imported).y2_title.as_deref(), Some("Margin (%)"));

    let reexported = deckcraft_pptx::export(&imported).expect("re-export");
    let reimported = deckcraft_pptx::import(&reexported).expect("re-import");
    assert_eq!(chart_of(&reimported).y2_title.as_deref(), Some("Margin (%)"));
}

#[test]
fn chart_without_secondary_y_axis_title_keeps_y2_title_none() {
    let imported = deckcraft_pptx::import(&combo_pptx()).expect("import");
    assert_eq!(chart_of(&imported).y2_title, None);
}
