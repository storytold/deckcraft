//! Major gridline styling (`<c:majorGridlines><c:spPr><a:ln>`) on the primary value axis is
//! imported from PPTX chart XML and preserved across round-trips (#3321).

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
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
    chart.gridlines = true;
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Styled Gridline Chart".into(),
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

fn with_major_gridlines(xml: &str, replacement: &str) -> String {
    if xml.contains("<c:majorGridlines/>") {
        return xml.replacen("<c:majorGridlines/>", replacement, 1);
    }
    if let Some(start) = xml.find("<c:majorGridlines>")
        && let Some(end_rel) = xml[start..].find("</c:majorGridlines>")
    {
        let end = start + end_rel + "</c:majorGridlines>".len();
        let mut out = String::with_capacity(xml.len() + replacement.len());
        out.push_str(&xml[..start]);
        out.push_str(replacement);
        out.push_str(&xml[end..]);
        return out;
    }
    panic!("no <c:majorGridlines> element in chart XML: {xml}");
}

#[test]
fn major_gridlines_style_imports_and_round_trips() {
    let grid = r#"<c:majorGridlines><c:spPr><a:ln w="6350"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill><a:prstDash val="dash"/></a:ln></c:spPr></c:majorGridlines>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| with_major_gridlines(xml, grid));
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let line = chart_of(&imported).gridlines_line.as_ref().expect("gridlines_line parsed");
    assert_eq!(line.width, Some(0.5));
    assert_eq!(line.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xCB, 0xD5, 0xE1)))));
    assert_eq!(line.dash, Some(Dash::Preset { name: "dash".into() }));

    let reexported = deckcraft_pptx::export(&imported).expect("re-export");
    let reimported = deckcraft_pptx::import(&reexported).expect("re-import");
    assert_eq!(chart_of(&reimported).gridlines_line.as_ref(), Some(line));
}

#[test]
fn major_gridlines_no_fill_is_preserved() {
    let grid = r#"<c:majorGridlines><c:spPr><a:ln><a:noFill/></a:ln></c:spPr></c:majorGridlines>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| with_major_gridlines(xml, grid));
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let chart = chart_of(&imported);
    assert!(!chart.gridlines, "noFill majorGridlines sets gridlines = false");
    assert_eq!(chart.gridlines_line, None, "noFill must not stay in gridlines_line after import");

    let reexported = deckcraft_pptx::export(&imported).expect("re-export");
    let reimported = deckcraft_pptx::import(&reexported).expect("re-import");
    assert!(!chart_of(&reimported).gridlines, "round-trip keeps gridlines disabled");
    assert_eq!(chart_of(&reimported).gridlines_line, None);
}

#[test]
fn major_gridlines_prefers_left_val_ax_over_preceding_bottom_val_ax() {
    let x_ax = r#"<c:valAx><c:axId val="1"/><c:scaling/><c:delete val="0"/><c:axPos val="b"/><c:majorGridlines><c:spPr><a:ln w="12700"><a:solidFill><a:srgbClr val="111111"/></a:solidFill></a:ln></c:spPr></c:majorGridlines><c:crossAx val="2"/></c:valAx>"#;
    let y_ax = r#"<c:valAx><c:axId val="2"/><c:scaling/><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines><c:spPr><a:ln w="25400"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:prstDash val="dot"/></a:ln></c:spPr></c:majorGridlines><c:crossAx val="1"/></c:valAx>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| {
        let Some(cat_start) = xml.find("<c:catAx>") else { panic!("no <c:catAx>") };
        let Some(val_end_rel) = xml[cat_start..].find("</c:valAx>") else { panic!("no </c:valAx>") };
        let end = cat_start + val_end_rel + "</c:valAx>".len();
        format!("{}{x_ax}{y_ax}{}", &xml[..cat_start], &xml[end..])
    });
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let line = chart_of(&imported).gridlines_line.as_ref().expect("gridlines_line parsed");
    assert_eq!(line.width, Some(2.0));
    assert_eq!(line.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xFF, 0x00, 0x00)))));
    assert_eq!(line.dash, Some(Dash::Preset { name: "dot".into() }));
}

#[test]
fn major_gridlines_preserves_color_transforms_and_line_props_on_unknown_color() {
    let grid = r#"<c:majorGridlines><c:spPr><a:ln w="12700"><a:solidFill><a:schemeClr val="accent1"><a:lumMod val="20000"/><a:lumOff val="80000"/></a:schemeClr></a:solidFill></a:ln></c:spPr></c:majorGridlines>"#;
    let imported = deckcraft_pptx::import(&patch_chart_xml(&chart_pptx(), |xml| with_major_gridlines(xml, grid))).expect("import transforms");
    let line = chart_of(&imported).gridlines_line.as_ref().expect("gridlines_line parsed");
    assert_eq!(
        line.fill,
        Some(Fill::solid(ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::LumMod(20_000)).with(ColorTransform::LumOff(80_000))))
    );

    let unknown_clr = r#"<c:majorGridlines><c:spPr><a:ln w="25400"><a:solidFill><a:unknownClr val="foo"/></a:solidFill><a:prstDash val="dash"/></a:ln></c:spPr></c:majorGridlines>"#;
    let imported =
        deckcraft_pptx::import(&patch_chart_xml(&chart_pptx(), |xml| with_major_gridlines(xml, unknown_clr))).expect("import unknown color");
    let line = chart_of(&imported).gridlines_line.as_ref().expect("gridlines_line parsed");
    assert_eq!(line.width, Some(2.0));
    assert_eq!(line.fill, None);
    assert_eq!(line.dash, Some(Dash::Preset { name: "dash".into() }));
}

#[test]
fn major_gridlines_uses_plot_group_ax_id_over_secondary_axis() {
    // Unreferenced left axis precedes the plot group's referenced right axis so position-only
    // selection would pick the wrong gridline style.
    let unref_ax = r#"<c:valAx><c:axId val="20"/><c:scaling/><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines><c:spPr><a:ln w="12700"><a:solidFill><a:srgbClr val="111111"/></a:solidFill></a:ln></c:spPr></c:majorGridlines><c:crossAx val="10"/></c:valAx>"#;
    let pri_ax = r#"<c:valAx><c:axId val="30"/><c:scaling/><c:delete val="0"/><c:axPos val="r"/><c:majorGridlines><c:spPr><a:ln w="38100"><a:solidFill><a:srgbClr val="00AA00"/></a:solidFill></a:ln></c:spPr></c:majorGridlines><c:crossAx val="10"/></c:valAx>"#;
    let patched = patch_chart_xml(&chart_pptx(), |xml| {
        let Some(ax_start) = xml.find("<c:valAx>") else { panic!("no <c:valAx>") };
        let Some(ax_end_rel) = xml[ax_start..].find("</c:valAx>") else { panic!("no </c:valAx>") };
        let end = ax_start + ax_end_rel + "</c:valAx>".len();
        let replaced = format!("{}{unref_ax}{pri_ax}{}", &xml[..ax_start], &xml[end..]);
        let Some(bar_end) = replaced.find("</c:barChart>") else { panic!("no </c:barChart>") };
        let before_bar = &replaced[..bar_end];
        let mut updated = before_bar.to_string();
        if let Some(last_ax) = updated.rfind("<c:axId ")
            && let Some(close) = updated[last_ax..].find("/>")
        {
            updated.replace_range(last_ax..last_ax + close + 2, r#"<c:axId val="30"/>"#);
        }
        format!("{updated}{}", &replaced[bar_end..])
    });
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let line = chart_of(&imported).gridlines_line.as_ref().expect("gridlines_line parsed");
    assert_eq!(line.width, Some(3.0));
    assert_eq!(line.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x00, 0xAA, 0x00)))));
}
