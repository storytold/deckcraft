//! A chart's deleted axes and legend entry (`c:delete val="1"`) survive an import and export, and a
//! value axis the user un-hides is shown again.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType};
use deckcraft_model::{LayoutType, Shape, ShapeId, ShapeKind, defaults};

fn chart_pptx(legend: Option<&str>) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut chart = Chart::sample(ChartType::Column);
    chart.legend = legend.map(str::to_string);
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Deleted Axes".into(),
        xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)),
        kind: ShapeKind::Chart(Box::new(chart)),
        ..Default::default()
    };
    slide.shapes.push(shape);
    p.slides.push(Arc::new(slide));
    deckcraft_pptx::export(&p).expect("export")
}

const SHOWN: &str = r#"<c:delete val="0"/>"#;
const DELETED: &str = r#"<c:delete val="1"/>"#;

/// Marks the first `c:delete` of the named axis as deleted.
fn delete_axis(xml: &str, axis: &str) -> String {
    let start = xml.find(&format!("<{axis}>")).unwrap_or_else(|| panic!("no {axis}: {xml}"));
    let at = start + xml[start..].find(SHOWN).unwrap_or_else(|| panic!("no delete in {axis}: {xml}"));
    format!("{}{DELETED}{}", &xml[..at], &xml[at + SHOWN.len()..])
}

/// Adds a legend entry that the legend leaves out, right after `c:legendPos`.
fn delete_legend_entry(xml: &str, idx: u32) -> String {
    let start = xml.find("<c:legendPos").expect("legend");
    let end = start + xml[start..].find("/>").expect("legendPos end") + "/>".len();
    format!(r#"{}<c:legendEntry><c:idx val="{idx}"/>{DELETED}</c:legendEntry>{}"#, &xml[..end], &xml[end..])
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

fn chart_xml(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).expect("entry");
        let name = entry.name().to_string();
        if name.starts_with("ppt/charts/chart") && name.ends_with(".xml") && !name.contains("_rels") {
            let mut data = String::new();
            entry.read_to_string(&mut data).expect("read");
            return data;
        }
    }
    panic!("no chart part in the export");
}

/// The text of one axis element, from its open tag to its close tag.
fn axis<'a>(xml: &'a str, name: &str) -> &'a str {
    let start = xml.find(&format!("<{name}>")).unwrap_or_else(|| panic!("no {name}: {xml}"));
    let end = start + xml[start..].find(&format!("</{name}>")).expect("axis close");
    &xml[start..end]
}

#[test]
fn chart_deleted_axes_and_legend_entry_survive_an_unchanged_round_trip() {
    let bytes = patch_chart_xml(&chart_pptx(Some("r")), |xml| delete_legend_entry(&delete_axis(&delete_axis(xml, "c:catAx"), "c:valAx"), 1));
    let imported = deckcraft_pptx::import(&bytes).expect("import");
    let xml = chart_xml(&deckcraft_pptx::export(&imported).expect("export"));
    assert!(axis(&xml, "c:catAx").contains(DELETED), "category axis: {xml}");
    assert!(axis(&xml, "c:valAx").contains(DELETED), "value axis: {xml}");
    assert!(xml.contains(r#"<c:legendEntry><c:idx val="1"/><c:delete val="1"/></c:legendEntry>"#), "legend entry: {xml}");
}

#[test]
fn chart_deleted_value_axis_is_shown_again_once_unhidden() {
    let bytes = patch_chart_xml(&chart_pptx(None), |xml| delete_axis(&delete_axis(xml, "c:catAx"), "c:valAx"));
    let mut imported = deckcraft_pptx::import(&bytes).expect("import");
    let slide = Arc::make_mut(&mut imported.slides[0]);
    for shape in &mut slide.shapes {
        if let ShapeKind::Chart(c) = &mut shape.kind {
            assert!(c.y_hidden, "the deleted value axis reads as hidden");
            c.y_hidden = false;
        }
    }
    let xml = chart_xml(&deckcraft_pptx::export(&imported).expect("export"));
    let val = axis(&xml, "c:valAx");
    assert!(val.contains(SHOWN), "value axis: {xml}");
    assert!(!val.contains(r#"<c:tickLblPos val="none"/>"#), "value axis: {xml}");
    assert!(axis(&xml, "c:catAx").contains(DELETED), "category axis: {xml}");
}
