//! Pie chart data labels beyond `c:showVal` (#1366): a series' `c:dLbls` asking for the category
//! name and percentage, each point's own `c:dLbl` (text as typed, delete, style, manual offset),
//! the group's `c:dLbls` as the fallback, and the round trip of all that with the per-point fills.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_color::{ColorTransform, SchemeSlot};
use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType, DataLabels, PointLabel};
use deckcraft_model::style::{ColorBase, ColorRef, Fill};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

/// A one-slide deck with `chart`.
fn deck_with(chart: Chart) -> Presentation {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut shape =
        Shape { id: ShapeId(p.alloc_id().expect("id")), name: "Pie".into(), xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)), ..Default::default() };
    shape.kind = ShapeKind::Chart(Box::new(chart));
    slide.shapes.push(shape);
    p.slides.push(Arc::new(slide));
    p
}

/// A one-slide deck whose sample pie chart (Q1–Q4: 4.2, 2.8, 3.6, 4.7) shows no labels.
fn pie_pptx() -> Vec<u8> {
    let mut chart = Chart::sample(ChartType::Pie);
    chart.data_labels = false;
    for s in &mut chart.series {
        s.data_labels = None;
    }
    deckcraft_pptx::export(&deck_with(chart)).expect("export")
}

/// Rewrite the chart part's XML through `f` and re-import the deck.
fn reimport(bytes: &[u8], f: impl Fn(&str) -> String) -> Presentation {
    deckcraft_pptx::import(&patch(bytes, f)).expect("import")
}

/// `bytes` with the chart part's XML rewritten through `f`.
fn patch(bytes: &[u8], f: impl Fn(&str) -> String) -> Vec<u8> {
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

/// The chart part's XML of an exported deck.
fn chart_xml(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).expect("entry");
        let name = entry.name().to_string();
        if name.starts_with("ppt/charts/chart") && name.ends_with(".xml") && !name.contains("_rels") {
            let mut xml = String::new();
            entry.read_to_string(&mut xml).expect("chart xml");
            return xml;
        }
    }
    panic!("no chart part in the deck");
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

const FLAGS: &str =
    r#"<c:showLegendKey val="0"/><c:showVal val="0"/><c:showCatName val="1"/><c:showSerName val="0"/><c:showPercent/><c:showBubbleSize val="0"/>"#;

/// The series' `c:dLbls` with `inner` before the show flags, in front of the categories.
fn with_series_labels(xml: &str, inner: &str) -> String {
    xml.replacen("<c:cat>", &format!(r#"<c:dLbls>{inner}{FLAGS}<c:showLeaderLines val="1"/></c:dLbls><c:cat>"#), 1)
}

/// Acceptance point 1: `showCatName` and a bare `showPercent` (true, as the schema's default) with `showVal` off:
/// each slice says its category and its share, on two lines.
#[test]
fn category_and_percent_labels_are_read() {
    let p = reimport(&pie_pptx(), |xml| with_series_labels(xml, ""));
    let c = chart_of(&p);
    let s = &c.series[0];
    assert_eq!(s.data_labels, Some(false), "the explicit showVal off is still read");
    let d = s.labels.as_ref().expect("the series' labels are read");
    assert!(d.category_name && d.percent && !d.series_name, "{d:?}");
    assert!(d.leader_lines);
    assert!(c.series_shows_labels(s), "the series shows labels although it shows no values");
    assert_eq!(c.point_label(s, 0).as_deref(), Some("Q1\n27%"));
    assert_eq!(c.point_label(s, 3).as_deref(), Some("Q4\n31%"));
}

/// Acceptance point 2: A point's own `c:dLbl`: its rich text shows as typed, line break included; a deleted one
/// shows nothing; the other points keep the composed text.
#[test]
fn a_points_own_text_and_delete_are_read() {
    let own = format!(
        r#"<c:dLbl><c:idx val="1"/><c:layout><c:manualLayout><c:x val="0.02"/><c:y val="-0.0012"/></c:manualLayout></c:layout><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr b="1"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr><a:t>Manage&#10;2%</a:t></a:r></a:p></c:rich></c:tx>{FLAGS}</c:dLbl><c:dLbl><c:idx val="2"/><c:delete val="1"/></c:dLbl>"#
    );
    let p = reimport(&pie_pptx(), |xml| with_series_labels(xml, &own));
    let c = chart_of(&p);
    let s = &c.series[0];
    let d = s.labels.as_ref().expect("labels");
    assert_eq!(d.points.len(), 2);
    let one = d.point(1).expect("point 1's own label");
    assert_eq!(one.text.as_deref(), Some("Manage\n2%"));
    assert_eq!(one.offset, Some((0.02, -0.0012)), "the manual offset is read");
    assert!(d.point(2).is_some_and(|p| p.delete));
    assert_eq!(c.point_label(s, 1).as_deref(), Some("Manage\n2%"), "the point's text shows verbatim");
    assert_eq!(c.point_label(s, 2), None, "the deleted point shows nothing");
    assert_eq!(c.point_label(s, 0).as_deref(), Some("Q1\n27%"), "the others compose theirs");
}

/// Acceptance point 3: Text size, weight and colour: a point's own `c:txPr` first, else the series' `c:dLbls/c:txPr`;
/// the series' `c:numFmt` sets the percentage's decimals and `c:separator` joins the parts.
#[test]
fn label_text_style_comes_from_the_point_then_the_series() {
    let inner = r#"<c:dLbl><c:idx val="0"/><c:txPr><a:bodyPr/><a:p><a:pPr><a:defRPr sz="1200"><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></a:defRPr></a:pPr></a:p></c:txPr></c:dLbl><c:numFmt formatCode="0.0%" sourceLinked="0"/><c:txPr><a:bodyPr/><a:p><a:pPr><a:defRPr sz="1800" b="1"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:defRPr></a:pPr></a:p></c:txPr>"#;
    let p = reimport(&pie_pptx(), |xml| {
        with_series_labels(xml, inner).replacen("<c:showLeaderLines", "<c:separator>; </c:separator><c:showLeaderLines", 1)
    });
    let c = chart_of(&p);
    let s = &c.series[0];
    let d = s.labels.as_ref().expect("labels");
    assert_eq!(d.size, Some(18.0));
    assert_eq!(d.bold, Some(true));
    assert!(matches!(&d.color, Some(ColorRef { base: ColorBase::Scheme { slot: SchemeSlot::Tx1 }, .. })), "{:?}", d.color);
    let own = d.point(0).expect("point 0's own style");
    assert_eq!(own.size, Some(12.0));
    assert_eq!(own.bold, None, "the point sets no weight: the series' applies");
    assert!(matches!(&own.color, Some(ColorRef { base: ColorBase::Scheme { slot: SchemeSlot::Bg1 }, .. })), "{:?}", own.color);
    assert_eq!(d.percent_format.as_deref(), Some("0.0%"));
    assert_eq!(d.separator.as_deref(), Some("; "));
    assert_eq!(c.point_label(s, 0).as_deref(), Some("Q1; 27.5%"));
}

/// Acceptance point 3b: A series without its own `c:dLbls` takes the group's, written after the last series.
#[test]
fn the_groups_labels_are_the_fallback() {
    let p = reimport(&pie_pptx(), |xml| xml.replacen("<c:firstSliceAng", &format!("<c:dLbls>{FLAGS}</c:dLbls><c:firstSliceAng"), 1));
    let c = chart_of(&p);
    let s = &c.series[0];
    let d = s.labels.as_ref().expect("the group's labels apply to the series");
    assert!(d.category_name && d.percent);
    assert_eq!(c.point_label(s, 1).as_deref(), Some("Q2\n18%"));
}

/// Acceptance point 4: A slice's `c:dPt/c:spPr/a:gradFill` is kept as a gradient of the theme accent it names,
/// with the stops' shade modifiers, for the renderer to paint the slice in its last stop.
#[test]
fn a_slices_gradient_fill_is_read_with_its_stops() {
    let dpt = r#"<c:dPt><c:idx val="0"/><c:bubble3D val="0"/><c:spPr><a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:schemeClr val="accent6"><a:shade val="51000"/></a:schemeClr></a:gs><a:gs pos="100000"><a:schemeClr val="accent6"><a:shade val="94000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill></c:spPr></c:dPt>"#;
    let p = reimport(&pie_pptx(), |xml| xml.replacen("<c:cat>", &format!("{dpt}<c:cat>"), 1));
    let c = chart_of(&p);
    let (idx, fill) = c.series[0].point_fills.first().expect("the point's fill");
    assert_eq!(*idx, 0);
    let Fill::Gradient(g) = fill else { panic!("a gradient, not {fill:?}") };
    let last = g.stops.iter().max_by(|a, b| a.pos.total_cmp(&b.pos)).expect("stops");
    assert!(matches!(last.color.base, ColorBase::Scheme { slot: SchemeSlot::Accent6 }), "{:?}", last.color);
    assert!(last.color.mods.contains(&ColorTransform::Shade(94000)), "the last stop keeps its shade: {:?}", last.color.mods);
}

/// Acceptance point 5: Round trip of an unchanged chart: the part is kept as read, so the flags, the points' own
/// text and the gradient fill come back.
#[test]
fn an_imported_pie_keeps_its_labels_and_fills_through_a_save() {
    let own =
        format!(r#"<c:dLbl><c:idx val="1"/><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>Own&#10;2%</a:t></a:r></a:p></c:rich></c:tx>{FLAGS}</c:dLbl>"#);
    let dpt = r#"<c:dPt><c:idx val="0"/><c:bubble3D val="0"/><c:spPr><a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:schemeClr val="accent6"><a:shade val="51000"/></a:schemeClr></a:gs><a:gs pos="100000"><a:schemeClr val="accent6"><a:shade val="94000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill></c:spPr></c:dPt>"#;
    let p = reimport(&pie_pptx(), |xml| with_series_labels(&xml.replacen("<c:cat>", &format!("{dpt}<c:cat>"), 1), &own));
    let before = chart_of(&p).clone();
    assert!(before.series[0].labels.is_some(), "the labels were read");
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).expect("export")).expect("import");
    let after = chart_of(&back);
    assert_eq!(after.series[0].labels, before.series[0].labels, "the labels survive");
    assert_eq!(after.series[0].point_fills, before.series[0].point_fills, "the gradient survives");
    assert_eq!(after.point_label(&after.series[0], 1).as_deref(), Some("Own\n2%"));
}

/// Acceptance point 5b: Round trip of a chart made here (no kept part): the flags, separator, the points' text,
/// delete, style and offset, and the point fills are written and read back.
#[test]
fn pie_labels_made_here_round_trip() {
    let mut chart = Chart::sample(ChartType::Pie);
    chart.data_labels = false;
    let s = &mut chart.series[0];
    s.data_labels = Some(false);
    s.point_fills = vec![(1, Fill::solid(ColorRef::scheme(SchemeSlot::Accent5).with(ColorTransform::Shade(75000))))];
    s.labels = Some(DataLabels {
        category_name: true,
        percent: true,
        separator: Some("; ".into()),
        percent_format: Some("0.0%".into()),
        leader_lines: true,
        size: Some(18.0),
        bold: Some(true),
        color: Some(ColorRef::scheme(SchemeSlot::Tx1)),
        points: vec![
            PointLabel {
                idx: 0,
                text: Some("Own\n2%".into()),
                color: Some(ColorRef::scheme(SchemeSlot::Bg1)),
                offset: Some((0.02, -0.05)),
                ..Default::default()
            },
            PointLabel { idx: 2, delete: true, ..Default::default() },
        ],
        ..Default::default()
    });
    let p = deck_with(chart);
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = chart_xml(&bytes);
    assert!(xml.contains(r#"<c:showCatName val="1"/>"#) && xml.contains(r#"<c:showPercent val="1"/>"#), "the flags are written: {xml}");
    let back = deckcraft_pptx::import(&bytes).expect("import");
    let c = chart_of(&back);
    let s = &c.series[0];
    assert_eq!(s.data_labels, Some(false));
    assert_eq!(s.labels, chart_of(&p).series[0].labels, "the labels read back as written");
    assert_eq!(s.point_fills, chart_of(&p).series[0].point_fills, "the point fill reads back as written");
    assert_eq!(c.point_label(s, 0).as_deref(), Some("Own\n2%"));
    assert_eq!(c.point_label(s, 1).as_deref(), Some("Q2; 18.3%"));
    assert_eq!(c.point_label(s, 2), None);
}

/// Acceptance point 6: A pie that only asks for its values keeps today's labels: one value per slice, and no
/// settings beyond `data_labels`.
#[test]
fn a_pie_with_values_only_is_unchanged() {
    let p = reimport(&pie_pptx(), |xml| xml.replacen("<c:cat>", "<c:dLbls><c:showVal/></c:dLbls><c:cat>", 1));
    let c = chart_of(&p);
    let s = &c.series[0];
    assert_eq!(s.data_labels, Some(true));
    assert_eq!(s.labels, None, "nothing beyond showVal to keep");
    assert_eq!(c.point_label(s, 0).as_deref(), Some("4.2"));
}
