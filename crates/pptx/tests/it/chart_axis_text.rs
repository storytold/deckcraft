//! The category axis' own label text (`c:catAx/c:txPr`) is read apart from the value axis' (#2405).
//! The chart is generated here from our own data and inline XML.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_color::Rgba;
use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{AxisText, Chart, ChartType};
use deckcraft_model::style::ColorRef;
use deckcraft_model::{LayoutType, Shape, ShapeId, ShapeKind, defaults};

/// A saved column chart whose category and value axes hold `cat` and `val`.
fn chart_with(cat: &str, val: &str) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    slide.shapes.push(Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)),
        kind: ShapeKind::Chart(Box::new(Chart::sample(ChartType::Column))),
        ..Default::default()
    });
    p.slides.push(Arc::new(slide));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).expect("entry");
        let name = entry.name().to_string();
        let mut data = vec![];
        entry.read_to_end(&mut data).expect("read");
        if name.starts_with("ppt/charts/chart") && name.ends_with(".xml") {
            let mut xml = String::from_utf8(data).expect("chart xml");
            for (axis, text) in [("catAx", cat), ("valAx", val)] {
                let (from, to) = (xml.find(&format!("<c:{axis}>")).expect(axis), xml.find(&format!("</c:{axis}>")).expect(axis));
                assert!(!xml[from..to].contains("<c:txPr>"), "{axis} has no text of its own yet");
                // `c:txPr` comes right before `c:crossAx`.
                let at = from + xml[from..to].find("<c:crossAx").expect("crossAx");
                xml.insert_str(at, text);
            }
            data = xml.into_bytes();
        }
        out.start_file(&name, zip::write::SimpleFileOptions::default()).expect("start");
        out.write_all(&data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

fn chart_of(p: &deckcraft_model::Presentation) -> &Chart {
    match &p.slides[0].shapes[0].kind {
        ShapeKind::Chart(c) => c,
        k => panic!("not a chart: {k:?}"),
    }
}

fn run(size: u32, bold: u8, rgb: &str) -> String {
    format!(r#"<a:defRPr sz="{size}" b="{bold}"><a:solidFill><a:srgbClr val="{rgb}"/></a:solidFill></a:defRPr>"#)
}

fn tx_pr(list: &str, para: &str) -> String {
    format!(r#"<c:txPr><a:bodyPr/><a:lstStyle>{list}</a:lstStyle><a:p><a:pPr>{para}</a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr>"#)
}

#[test]
fn the_category_axis_keeps_its_own_text() {
    let blue = Some(ColorRef::rgb(Rgba::rgb(0x00, 0x70, 0xC0)));
    let own = AxisText { size: Some(24.0), bold: Some(true), color: blue };
    let value = tx_pr("", &run(1600, 0, "00B050"));
    let deck = deckcraft_pptx::import(&chart_with(&tx_pr("", &run(2400, 1, "0070C0")), &value)).expect("import");
    let c = chart_of(&deck);
    assert_eq!(c.cat_axis_text.as_ref(), Some(&own));
    assert_eq!((c.text_size, c.text_color.clone()), (Some(16.0), Some(ColorRef::rgb(Rgba::rgb(0x00, 0xB0, 0x50)))), "the value axis' stays its own");
    let again = deckcraft_pptx::import(&deckcraft_pptx::export(&deck).expect("export")).expect("import");
    assert_eq!(chart_of(&again).cat_axis_text.as_ref(), Some(&own), "after a save");

    // The paragraph's properties win; the list style fills in what they leave out.
    let list = format!("<a:lvl1pPr>{}</a:lvl1pPr>", run(900, 1, "0070C0"));
    let deck = deckcraft_pptx::import(&chart_with(&tx_pr(&list, r#"<a:defRPr sz="2400"/>"#), &value)).expect("import");
    assert_eq!(chart_of(&deck).cat_axis_text.as_ref(), Some(&own));

    // A size that is no size is left to the next place that gives one, then to the chart.
    let bad = r#"<a:defRPr sz="0" b="1"/>"#;
    let deck = deckcraft_pptx::import(&chart_with(&tx_pr(&list.replace("900", "2400"), bad), &value)).expect("import");
    assert_eq!(chart_of(&deck).cat_axis_text.as_ref(), Some(&own));
    let deck = deckcraft_pptx::import(&chart_with(&tx_pr("", bad), &value)).expect("import");
    assert_eq!(chart_of(&deck).cat_axis_text, Some(AxisText { size: None, bold: Some(true), color: None }));

    let deck = deckcraft_pptx::import(&chart_with("", &value)).expect("import");
    assert_eq!(chart_of(&deck).cat_axis_text, None);
}
