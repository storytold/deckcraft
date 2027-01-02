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

const WORKBOOK: &[u8] = b"chart-workbook-bytes-v1";
const EMBED: &str = "ppt/embeddings/Microsoft_Excel_Worksheet1.xlsx";

/// `deck(chart)` with the chart part's relationship `rId1` pointing at a real embedded workbook.
fn deck_with_workbook(chart: &str) -> Vec<u8> {
    let src = deck(chart);
    let mut zip = zip::ZipArchive::new(Cursor::new(src)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = vec![];
        f.read_to_end(&mut data).expect("read");
        if name == "[Content_Types].xml" {
            let types = String::from_utf8(data).expect("content types");
            let embed = r#"<Override PartName="/ppt/embeddings/Microsoft_Excel_Worksheet1.xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/></Types>"#;
            data = types.replacen("</Types>", embed, 1).into_bytes();
        }
        out.start_file(&name, opts).expect("start");
        out.write_all(&data).expect("write");
    }
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/package" Target="../embeddings/Microsoft_Excel_Worksheet1.xlsx"/></Relationships>"#;
    out.start_file("ppt/charts/_rels/chart1.xml.rels", opts).expect("rels");
    out.write_all(rels.as_bytes()).expect("rels bytes");
    out.start_file(EMBED, opts).expect("embed");
    out.write_all(WORKBOOK).expect("workbook");
    out.finish().expect("finish").into_inner()
}

/// The names of a saved file's parts and its chart relationships.
fn workbook_parts(saved: &[u8]) -> (Vec<String>, String) {
    let mut zip = zip::ZipArchive::new(Cursor::new(saved)).expect("zip");
    let names = zip.file_names().map(String::from).collect::<Vec<_>>();
    let mut rels = String::new();
    if let Ok(mut f) = zip.by_name("ppt/charts/_rels/chart1.xml.rels") {
        f.read_to_string(&mut rels).expect("read");
    }
    (names, rels)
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
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let src = deck_with_workbook(&chart);
    assert_eq!(first_chart(&src).kept.parts.iter().filter(|p| p.bytes == WORKBOOK).count(), 1, "the workbook is kept on import");
    let (saved, xml) = edit(&src, json!({"series": [{"name": "Q2", "values": [1.0, 2.0, 3.0]}]}));
    assert!(!xml.contains("externalData"), "{xml}");
    assert!(xml.contains(r#"sz="1800""#), "{xml}");
    let (names, rels) = workbook_parts(&saved);
    assert!(names.iter().all(|n| !n.starts_with("ppt/embeddings/")), "{names:?}");
    assert!(!rels.contains("embeddings"), "{rels}");
}

/// Data that equals the chart's own leaves the part and its workbook alone: the workbook is not stale.
#[test]
fn chart_data_without_a_change_keeps_the_workbook() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let src = deck_with_workbook(&chart);
    for params in [json!({}), json!({"categories": ["Alpha", "Beta", "Gamma"], "series": [{"name": "Q1", "values": [50.5, 30.2, 19.3]}]})] {
        let (saved, xml) = edit(&src, params);
        assert!(xml.contains("externalData"), "{xml}");
        let (names, rels) = workbook_parts(&saved);
        assert!(names.iter().any(|n| n.starts_with("ppt/embeddings/")), "{names:?}");
        assert!(rels.contains("embeddings"), "{rels}");
        let mut zip = zip::ZipArchive::new(Cursor::new(saved.as_slice())).expect("zip");
        let name = names.iter().find(|n| n.starts_with("ppt/embeddings/")).expect("workbook");
        let mut bytes = vec![];
        zip.by_name(name).expect("workbook part").read_to_end(&mut bytes).expect("read");
        assert_eq!(bytes, WORKBOOK);
    }
}

#[test]
fn chart_data_drops_a_workbook_link_inside_alternate_content() {
    let link = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="c14" xmlns:c14="http://schemas.microsoft.com/office/drawing/2007/8/2/chart"><c:externalData r:id="rId99"/></mc:Choice></mc:AlternateContent>"#;
    let chart = chart_part("").replace("</c:chartSpace>", &format!("{link}</c:chartSpace>"));
    let (_, xml) = edit(&deck(&chart), json!({"series": [{"name": "Q2", "values": [1.0, 2.0, 3.0]}]}));
    assert!(!xml.contains("externalData"), "{xml}");
    assert!(xml.contains(r#"sz="1800""#), "{xml}");
}

/// The imported chart with `n` points per cache, and the same with its values reversed. The first
/// and last value points carry a `formatCode` of their own.
fn large_cache(n: usize) -> (Chart, Chart) {
    let points = |v: &str| (0..n).map(|i| format!(r#"<c:pt idx="{i}"><c:v>{v}{i}</c:v></c:pt>"#)).collect::<String>();
    let mut part = chart_part("").replace(r#"<c:ptCount val="3"/>"#, &format!(r#"<c:ptCount val="{n}"/>"#));
    for (from, to) in [("<c:v>Alpha</c:v>", points("c")), ("<c:v>50.5</c:v>", points(""))] {
        let start = part[..part.find(from).expect("cache")].rfind("<c:pt ").expect("point");
        let end = start + part[start..].find("</c:strCache>").into_iter().chain(part[start..].find("</c:numCache>")).min().expect("end");
        part.replace_range(start..end, &to);
    }
    for idx in [0, n - 1] {
        part = part.replace(&format!(r#"<c:pt idx="{idx}"><c:v>{idx}</c:v>"#), &format!(r#"<c:pt idx="{idx}" formatCode="f{idx}"><c:v>{idx}</c:v>"#));
    }
    let old = first_chart(&deck(&part));
    assert_eq!(old.series[0].values.len(), n);
    let mut new = old.clone();
    new.series[0].values.reverse();
    (old, new)
}

/// A large cache is patched, and each point keeps its own attributes.
#[test]
fn chart_data_patches_a_large_cache_by_point_index() {
    const N: usize = 100_000;
    let (old, new) = large_cache(N);
    let patched = deckcraft_pptx::replace_chart_data(&old, &new).expect("patched");
    assert_eq!(patched.series[0].values, new.series[0].values);
    let xml = patched.raw.as_deref().unwrap_or_default();
    for (idx, value) in [(0, N - 1), (N - 1, 0)] {
        let point = format!(r#"<c:pt idx="{idx}" formatCode="f{idx}"><c:v>{value}</c:v></c:pt>"#);
        assert!(xml.contains(&point), "point {idx} lost its own attributes");
    }
}

/// The old points are looked up by index, not searched for each new one (#1046): four times the
/// points take about four times as long, a search per point about sixteen times. Run it with
/// `cargo test -p deckcraft-pptx --test it -- --ignored large_cache`.
#[test]
#[ignore = "benchmark: measures time"]
fn benchmark_large_cache_patching_scales_linearly() {
    let fastest = |n: usize| {
        let (old, new) = large_cache(n);
        let run = || {
            let t = std::time::Instant::now();
            assert!(deckcraft_pptx::replace_chart_data(&old, &new).is_some());
            t.elapsed()
        };
        run().min(run()).min(run())
    };
    let (small, large) = (fastest(20_000), fastest(80_000));
    println!("20000 points: {small:?}, 80000 points: {large:?}");
    assert!(large < small * 9, "not linear: {small:?} -> {large:?}");
}

fn linked_chart() -> Chart {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    first_chart(&deck_with_workbook(&chart))
}

fn with_new_values(old: &Chart) -> Chart {
    let mut new = old.clone();
    new.series[0].values = vec![Some(1.0), Some(2.0), Some(3.0)];
    new
}

/// A part another relationship of the chart still reaches stays, with that relationship.
#[test]
fn chart_data_keeps_a_part_a_remaining_relationship_still_reaches() {
    let mut old = linked_chart();
    let mut other = old.kept.rels.iter().find(|r| r.id == "rId1").expect("workbook relationship").clone();
    other.id = "rId2".into();
    other.part = other.part.to_uppercase();
    old.kept.rels.push(other);
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(!patched.raw.as_deref().unwrap_or_default().contains("externalData"));
    assert_eq!(patched.kept.rels.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["rId2"]);
    assert!(patched.kept.parts.iter().any(|p| p.bytes == WORKBOOK), "the part the other relationship needs was dropped");
}

/// A relationship and its part that differ only by case are the same part: the workbook goes.
#[test]
fn chart_data_drops_a_workbook_whose_name_differs_by_case() {
    let mut old = linked_chart();
    for p in &mut old.kept.parts {
        p.name = p.name.to_uppercase();
    }
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(patched.kept.rels.is_empty() && patched.kept.parts.is_empty(), "{:?}", patched.kept);
}

/// `deck_with_workbook` plus a kept drawing whose own relationship targets the workbook as `target`.
fn deck_with_drawing_using_workbook(chart: &str, target: &str) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(Cursor::new(deck_with_workbook(chart))).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = vec![];
        f.read_to_end(&mut data).expect("read");
        if name == "ppt/charts/_rels/chart1.xml.rels" {
            let drawing = r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartUserShapes" Target="../drawings/drawing1.xml"/></Relationships>"#;
            data = String::from_utf8(data).expect("rels").replacen("</Relationships>", drawing, 1).into_bytes();
        }
        out.start_file(&name, opts).expect("start");
        out.write_all(&data).expect("write");
    }
    out.start_file("ppt/drawings/drawing1.xml", opts).expect("drawing");
    out.write_all(br#"<c:userShapes xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"/>"#).expect("drawing bytes");
    out.start_file("ppt/drawings/_rels/drawing1.xml.rels", opts).expect("drawing rels");
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/package" Target="{target}"/></Relationships>"#
    );
    out.write_all(rels.as_bytes()).expect("drawing rels bytes");
    out.finish().expect("finish").into_inner()
}

/// A kept part that uses the workbook itself keeps it; only the chart's own link goes.
#[test]
fn chart_data_keeps_a_workbook_a_kept_part_still_reaches() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    for target in ["../embeddings/Microsoft_Excel_Worksheet1.xlsx", "../Embeddings/MICROSOFT_EXCEL_WORKSHEET1.XLSX"] {
        let src = deck_with_drawing_using_workbook(&chart, target);
        let (saved, xml) = edit(&src, json!({"series": [{"name": "Q2", "values": [1.0, 2.0, 3.0]}]}));
        assert!(!xml.contains("externalData"), "{xml}");
        let (_, rels) = workbook_parts(&saved);
        assert!(!rels.contains("embeddings") && rels.contains("drawing"), "{rels}");
        let kept = first_chart(&saved).kept;
        assert!(kept.parts.iter().any(|p| p.bytes == WORKBOOK), "{target}: the drawing lost its workbook: {:?}", kept.parts);
    }
}

/// Import drops bytes over its budget; a kept part's relationships are then unknown.
#[test]
fn chart_data_keeps_the_workbook_when_a_kept_parts_relationships_are_unknown() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let mut old = first_chart(&deck_with_drawing_using_workbook(&chart, "../embeddings/Microsoft_Excel_Worksheet1.xlsx"));
    for p in old.kept.parts.iter_mut().filter(|p| p.name.ends_with(".rels")) {
        p.bytes.clear();
    }
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(patched.kept.parts.iter().any(|p| p.bytes == WORKBOOK), "{:?}", patched.kept.parts);
}

/// A kept part that does not use the workbook is no reason to keep it.
#[test]
fn chart_data_drops_a_workbook_no_kept_part_reaches() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let old = first_chart(&deck_with_drawing_using_workbook(&chart, "../embeddings/Other.xlsx"));
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(patched.kept.parts.iter().any(|p| p.name.ends_with("drawing1.xml")), "{:?}", patched.kept.parts);
    assert!(patched.kept.parts.iter().all(|p| p.bytes != WORKBOOK), "{:?}", patched.kept.parts);
}

/// A stale part's own relationships keep their targets only when something else reaches that part.
#[test]
fn chart_data_follows_a_stale_parts_relationships_only_when_it_is_reached() {
    const SECOND: &[u8] = b"second-workbook";
    let second_link = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Fallback><c:externalData r:id="rId3"/></mc:Fallback></mc:AlternateContent>"#;
    let chart = chart_part("").replace("</c:chartSpace>", &format!(r#"<c:externalData r:id="rId1"/>{second_link}</c:chartSpace>"#));
    for (target, reached) in [("../embeddings/Other.xlsx", false), ("../embeddings/Microsoft_Excel_Worksheet1.xlsx", true)] {
        let mut old = first_chart(&deck_with_drawing_using_workbook(&chart, target));
        let mut rel = old.kept.rels.iter().find(|r| r.id == "rId1").expect("workbook relationship").clone();
        rel.id = "rId3".into();
        rel.part = "ppt/embeddings/second.xlsx".into();
        old.kept.rels.push(rel);
        let mut part = old.kept.parts.iter().find(|p| p.bytes == WORKBOOK).expect("workbook").clone();
        part.name = "ppt/embeddings/second.xlsx".into();
        part.bytes = SECOND.to_vec();
        old.kept.parts.push(part.clone());
        // The first workbook's own relationships reach the second one.
        part.name = "ppt/embeddings/_rels/Microsoft_Excel_Worksheet1.xlsx.rels".into();
        part.bytes = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/package" Target="second.xlsx"/></Relationships>"#.to_vec();
        old.kept.parts.push(part);

        let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
        for bytes in [WORKBOOK, SECOND] {
            assert_eq!(patched.kept.parts.iter().any(|p| p.bytes == bytes), reached, "{target}: {:?}", patched.kept.parts);
        }
    }
}

/// The workbook's own relationships leave with it, and stay with it.
#[test]
fn chart_data_drops_or_keeps_a_workbooks_own_relationships_with_it() {
    const RELS: &str = "ppt/embeddings/_rels/Microsoft_Excel_Worksheet1.xlsx.rels";
    let mut old = linked_chart();
    let mut rels = old.kept.parts.iter().find(|p| p.bytes == WORKBOOK).expect("workbook").clone();
    rels.name = RELS.into();
    rels.bytes = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#.to_vec();
    old.kept.parts.push(rels);
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(patched.kept.parts.is_empty(), "{:?}", patched.kept.parts);

    let mut other = old.kept.rels.iter().find(|r| r.id == "rId1").expect("workbook relationship").clone();
    other.id = "rId2".into();
    old.kept.rels.push(other);
    let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
    assert!(patched.kept.parts.iter().any(|p| p.name == RELS), "{:?}", patched.kept.parts);
}

/// A kept part's target finds the workbook under the name it is stored as, `%20` and all.
#[test]
fn chart_data_keeps_a_workbook_stored_under_an_escaped_or_a_decoded_name() {
    let chart = chart_part("").replace("</c:chartSpace>", r#"<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#);
    let old = first_chart(&deck_with_drawing_using_workbook(&chart, "../embeddings/My%20Book.xlsx"));
    for stored in ["ppt/embeddings/My%20Book.xlsx", "ppt/embeddings/My Book.xlsx"] {
        let mut old = old.clone();
        old.kept.rels.iter_mut().filter(|r| r.id == "rId1").for_each(|r| r.part = stored.into());
        old.kept.parts.iter_mut().filter(|p| p.bytes == WORKBOOK).for_each(|p| p.name = stored.into());
        let patched = deckcraft_pptx::replace_chart_data(&old, &with_new_values(&old)).expect("patched");
        assert!(patched.kept.parts.iter().any(|p| p.bytes == WORKBOOK), "{stored}: the drawing lost its workbook");
    }
}
