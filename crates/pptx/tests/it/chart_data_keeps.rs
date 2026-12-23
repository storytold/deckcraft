//! `chart.data` on an imported chart changes the data and nothing else (issue #1046).

use deckcraft_engine::Session;
use deckcraft_model::chart::{Chart, ChartType};
use deckcraft_model::{LayoutType, Shape, ShapeId, ShapeKind, Xfrm, defaults};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

const CHART_PART: &str = "ppt/charts/chart1.xml";
const PERCENT: &str = "0.0&quot;%&quot;";

/// A doughnut chart part as PowerPoint writes one: formats on the cached values and labels, its
/// own label and legend sizes, and an automatic title (no `c:title`).
fn chart_part(title: &str) -> String {
    let size =
        |sz: u32| format!(r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="{sz}"/></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr>"#);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><c:chart>{title}<c:autoTitleDeleted val="0"/><c:plotArea><c:doughnutChart><c:varyColors val="1"/><c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Q1</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>Sheet1!$A$2:$A$4</c:f><c:strCache><c:ptCount val="3"/><c:pt idx="0"><c:v>Alpha</c:v></c:pt><c:pt idx="1"><c:v>Beta</c:v></c:pt><c:pt idx="2"><c:v>Gamma</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>Sheet1!$B$2:$B$4</c:f><c:numCache><c:formatCode>{PERCENT}</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>50.5</c:v></c:pt><c:pt idx="1"><c:v>30.2</c:v></c:pt><c:pt idx="2"><c:v>19.3</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser><c:dLbls><c:numFmt formatCode="{PERCENT}" sourceLinked="0"/>{labels}<c:showLegendKey val="0"/><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showBubbleSize val="0"/></c:dLbls><c:firstSliceAng val="0"/><c:holeSize val="50"/></c:doughnutChart></c:plotArea><c:legend><c:legendPos val="r"/><c:overlay val="0"/>{legend}</c:legend><c:plotVisOnly val="1"/></c:chart></c:chartSpace>"#,
        labels = size(1600),
        legend = size(1800),
    )
}

/// A one-slide deck whose chart part is `chart`.
fn deck(chart: &str) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut shape = Shape { id: ShapeId(p.alloc_id().expect("id")), xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)), ..Default::default() };
    shape.kind = ShapeKind::Chart(Box::new(Chart::sample(ChartType::Doughnut)));
    slide.shapes.push(shape);
    p.slides.push(Arc::new(slide));
    let mut zip = zip::ZipArchive::new(Cursor::new(deckcraft_pptx::export(&p).expect("export"))).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = vec![];
        f.read_to_end(&mut data).expect("read");
        if name == CHART_PART {
            data = chart.as_bytes().to_vec();
        }
        out.start_file(&name, zip::write::SimpleFileOptions::default()).expect("start");
        out.write_all(&data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

fn first_chart(bytes: &[u8]) -> Chart {
    let p = deckcraft_pptx::import(bytes).expect("import");
    p.slides[0]
        .shapes
        .iter()
        .find_map(|s| match &s.kind {
            ShapeKind::Chart(c) => Some((**c).clone()),
            _ => None,
        })
        .expect("chart")
}

/// Open `src`, run `chart.data`, save as PPTX; the saved file and its chart XML.
fn edit(src: &[u8], mut params: Value) -> (Vec<u8>, String) {
    let mut s = Session::new();
    s.execute("file.openBytes", &json!({"name": "a.pptx", "data": deckcraft_engine::cmd::base64_encode(src)})).expect("open");
    params["id"] = json!(s.doc().expect("doc").doc.slides[0].shapes[0].id.0);
    s.execute("chart.data", &params).expect("chart.data");
    let saved = deckcraft_pptx::export(&s.doc().expect("doc").doc).expect("export");
    let mut zip = zip::ZipArchive::new(Cursor::new(saved.as_slice())).expect("zip");
    let mut xml = String::new();
    zip.by_name(CHART_PART).expect("chart part").read_to_string(&mut xml).expect("read");
    drop(zip);
    (saved, xml)
}

#[test]
fn chart_data_keeps_number_formats_text_sizes_and_the_automatic_title() {
    let src = deck(&chart_part(""));
    assert_eq!(first_chart(&src).title.as_deref(), Some("Q1"), "the automatic title shows the series name");
    let (saved, xml) = edit(&src, json!({"series": [{"name": "Q2", "values": [48.1, null, 20.9]}]}));
    assert!(xml.contains(r#"<c:formatCode>0.0"%"</c:formatCode>"#), "{xml}");
    assert!(xml.contains(&format!(r#"<c:numFmt formatCode="{PERCENT}" sourceLinked="0"/>"#)), "{xml}");
    assert!(xml.contains(r#"sz="1600""#) && xml.contains(r#"sz="1800""#), "{xml}");
    assert!(!xml.contains("<c:title>") && xml.contains(r#"<c:autoTitleDeleted val="0"/>"#), "{xml}");
    let c = first_chart(&saved);
    assert_eq!(c.title.as_deref(), Some("Q2"));
    assert_eq!(c.series[0].name, "Q2");
    assert_eq!(c.series[0].values, [Some(48.1), None, Some(20.9)]);
    assert_eq!(c.categories, ["Alpha", "Beta", "Gamma"]);
}

#[test]
fn chart_data_replaces_categories_of_another_length_and_keeps_an_explicit_title() {
    let title = r#"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>Q1</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>"#;
    let (saved, xml) = edit(&deck(&chart_part(title)), json!({"categories": ["A & B", "C"], "series": [{"name": "Q2", "values": [1.0, 2.0]}]}));
    assert!(xml.contains(PERCENT) && xml.contains(r#"sz="1600""#), "{xml}");
    let c = first_chart(&saved);
    assert_eq!(c.title.as_deref(), Some("Q1"), "a title the author typed stays");
    assert_eq!(c.categories, ["A & B", "C"]);
    assert_eq!(c.series[0].values, [Some(1.0), Some(2.0)]);
}

/// The embedded workbook still holds the old numbers, so the edited chart must not link to it.
#[test]
fn chart_data_drops_the_link_to_the_stale_workbook() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId99"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let (_, xml) = edit(&deck(&chart), json!({"series": [{"name": "Q2", "values": [1.0, 2.0, 3.0]}]}));
    assert!(!xml.contains("externalData"), "{xml}");
    assert!(xml.contains(r#"sz="1800""#), "{xml}");
}

#[test]
fn chart_data_drops_a_workbook_link_inside_alternate_content() {
    let link = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="c14" xmlns:c14="http://schemas.microsoft.com/office/drawing/2007/8/2/chart"><c:externalData r:id="rId99"/></mc:Choice></mc:AlternateContent>"#;
    let chart = chart_part("").replace("</c:chartSpace>", &format!("{link}</c:chartSpace>"));
    let (_, xml) = edit(&deck(&chart), json!({"series": [{"name": "Q2", "values": [1.0, 2.0, 3.0]}]}));
    assert!(!xml.contains("externalData"), "{xml}");
    assert!(xml.contains(r#"sz="1800""#), "{xml}");
}

/// The old points are looked up by index, not searched for each new one (#1046).
#[test]
fn chart_data_patches_a_large_cache_in_linear_time() {
    const N: usize = 100_000;
    let points = |v: &str| (0..N).map(|i| format!(r#"<c:pt idx="{i}"><c:v>{v}{i}</c:v></c:pt>"#)).collect::<String>();
    let mut part = chart_part("").replace(r#"<c:ptCount val="3"/>"#, &format!(r#"<c:ptCount val="{N}"/>"#));
    for (from, to) in [("<c:v>Alpha</c:v>", points("c")), ("<c:v>50.5</c:v>", points(""))] {
        let start = part[..part.find(from).expect("cache")].rfind("<c:pt ").expect("point");
        let end = start + part[start..].find("</c:strCache>").into_iter().chain(part[start..].find("</c:numCache>")).min().expect("end");
        part.replace_range(start..end, &to);
    }
    let old = first_chart(&deck(&part));
    assert_eq!(old.series[0].values.len(), N);
    let mut new = old.clone();
    new.series[0].values.reverse();

    let t = std::time::Instant::now();
    let patched = deckcraft_pptx::replace_chart_data(&old, &new).expect("patched");
    let took = t.elapsed();
    assert_eq!(patched.series[0].values, new.series[0].values);
    // Generous for a debug build on a busy machine; a search per point takes minutes.
    assert!(took.as_secs() < 60, "{took:?}");
    println!("patched {N} points in {took:?}");
}
