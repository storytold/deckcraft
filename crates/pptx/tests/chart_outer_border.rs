//! Outer chart border (`<c:chartSpace><c:spPr><a:ln>`) is imported from PPTX chart XML and
//! preserved across round-trips (#3322).

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_color::Rgba;
use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType};
use deckcraft_model::style::{ColorRef, Dash, Fill};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn chart_pptx() -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut chart = Chart::sample(ChartType::Column);
    chart.chart_fill = Some(Fill::solid(ColorRef::rgb(Rgba::WHITE)));
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Bordered Chart".into(),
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

fn with_chart_space_ln(xml: &str, ln_xml: &str) -> String {
    if let Some(chart_end) = xml.find("</c:chart>")
        && let Some(rel) = xml[chart_end..].find("</c:spPr>")
    {
        let pos = chart_end + rel;
        let mut out = String::with_capacity(xml.len() + ln_xml.len());
        out.push_str(&xml[..pos]);
        out.push_str(ln_xml);
        out.push_str(&xml[pos..]);
        return out;
    }
    xml.replacen("</c:chartSpace>", &format!("<c:spPr>{ln_xml}</c:spPr></c:chartSpace>"), 1)
}

#[test]
fn chart_outer_border_imports_and_round_trips() {
    let ln = r#"<a:ln w="19050"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill><a:prstDash val="dash"/></a:ln>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| with_chart_space_ln(xml, ln));
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let line = chart_of(&imported).chart_line.as_ref().expect("chart_line parsed");
    assert_eq!(line.width, Some(1.5));
    assert_eq!(line.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xCB, 0xD5, 0xE1)))));
    assert_eq!(line.dash, Some(Dash::Preset { name: "dash".into() }));

    let reexported = deckcraft_pptx::export(&imported).expect("re-export");
    let reimported = deckcraft_pptx::import(&reexported).expect("re-import");
    assert_eq!(chart_of(&reimported).chart_line.as_ref(), Some(line));
}

#[test]
fn chart_outer_border_no_fill_is_preserved() {
    let ln = r#"<a:ln><a:noFill/></a:ln>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| with_chart_space_ln(xml, ln));
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let line = chart_of(&imported).chart_line.as_ref().expect("chart_line parsed");
    assert_eq!(line.fill, Some(Fill::None));
}
