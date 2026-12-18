//! Scatter charts drawn as lines (#2829): `c:scatterStyle`, each series' `c:marker` (a `none`
//! symbol, its `c:size`) and the horizontal value axis' bounds, major unit and number format are
//! read from the chart part and survive a save and load.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType, ScatterStyle};
use deckcraft_model::style::{ColorRef, Fill, Line};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

/// A one-slide deck holding `chart`, saved as a `.pptx`.
fn deck_pptx(chart: Chart) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Scatter".into(),
        xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)),
        ..Default::default()
    };
    shape.kind = ShapeKind::Chart(Box::new(chart));
    slide.shapes.push(shape);
    p.slides.push(Arc::new(slide));
    deckcraft_pptx::export(&p).expect("export")
}

/// The sample scatter (three series, x 1…4) as DeckCraft saves it: markers only.
fn scatter_pptx() -> Vec<u8> {
    deck_pptx(Chart::sample(ChartType::Scatter))
}

/// Rewrite the chart part's XML through `f` and re-import the deck.
fn reimport(bytes: &[u8], f: impl Fn(&str) -> String) -> Presentation {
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
    let patched = out.finish().expect("finish").into_inner();
    deckcraft_pptx::import(&patched).expect("import")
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

/// Replace the `n`th occurrence of `from` in `s`.
fn replace_nth(s: &str, from: &str, to: &str, n: usize) -> String {
    let mut at = 0;
    for _ in 0..n {
        at = s[at..].find(from).map(|i| at + i + from.len()).unwrap_or_else(|| panic!("{from} #{n} in {s}"));
    }
    let i = s[at..].find(from).map(|i| at + i).unwrap_or_else(|| panic!("{from} #{n} in {s}"));
    format!("{}{to}{}", &s[..i], &s[i + from.len()..])
}

/// The issue's chart: `lineMarker` with every series' own line and `symbol none`, one series
/// with a sized square, and the horizontal value axis fixed to 1.5…3.5 by 0.5 in `0.0`.
#[test]
fn scatter_style_markers_and_x_axis_are_read() {
    let p = reimport(&scatter_pptx(), |xml| {
        // A series' name is the `c:tx` right before its `c:xVal` (the title has one too); each
        // patched series no longer matches, so the next untouched one is always the first.
        let own = |colour: &str, marker: &str| {
            format!(
                r#"</c:tx><c:spPr><a:ln w="28575" cap="rnd"><a:solidFill><a:srgbClr val="{colour}"/></a:solidFill></a:ln></c:spPr><c:marker>{marker}</c:marker><c:xVal>"#
            )
        };
        let xml = replace_nth(xml, "</c:tx><c:xVal>", &own("00FFFF", r#"<c:symbol val="none"/>"#), 0);
        let xml = replace_nth(&xml, "</c:tx><c:xVal>", &own("6600FF", r#"<c:symbol val="square"/><c:size val="9"/>"#), 0);
        let xml = replace_nth(&xml, "</c:tx><c:xVal>", &own("FF0000", r#"<c:symbol val="none"/>"#), 0);
        assert!(xml.contains(r#"<c:scatterStyle val="marker"/>"#), "the sample saves as markers only: {xml}");
        let xml = xml.replace(r#"<c:scatterStyle val="marker"/>"#, r#"<c:scatterStyle val="lineMarker"/>"#);
        // The horizontal axis is the first value axis the writer puts out (axId 50001).
        let xml = replace_nth(
            &xml,
            r#"<c:scaling><c:orientation val="minMax"/></c:scaling>"#,
            r#"<c:scaling><c:orientation val="minMax"/><c:max val="3.5"/><c:min val="1.5"/></c:scaling>"#,
            0,
        );
        let xml = replace_nth(&xml, r#"<c:numFmt formatCode="General" sourceLinked="1"/>"#, r#"<c:numFmt formatCode="0.0" sourceLinked="0"/>"#, 0);
        replace_nth(&xml, "</c:valAx>", r#"<c:majorUnit val="0.5"/></c:valAx>"#, 0)
    });
    let c = chart_of(&p);
    assert_eq!(c.scatter_style, ScatterStyle::LineMarker);
    assert_eq!(c.series[0].marker.as_deref(), Some("none"), "a `none` symbol is kept apart from no symbol");
    assert_eq!(c.series[0].marker_size, None);
    assert_eq!((c.series[1].marker.as_deref(), c.series[1].marker_size), (Some("square"), Some(9.0)));
    assert_eq!(c.series[2].marker.as_deref(), Some("none"));
    assert!(matches!(c.series[0].line.as_ref().and_then(|l| l.fill.as_ref()), Some(Fill::Solid { .. })), "the series' own line is read");
    assert!(c.scatter_series_line(&c.series[0]) && !c.scatter_series_markers(&c.series[0]), "lines, no markers");
    assert!(c.scatter_series_markers(&c.series[1]));
    assert_eq!((c.x_min, c.x_max, c.x_major), (Some(1.5), Some(3.5), Some(0.5)));
    assert_eq!(c.x_format.as_deref(), Some("0.0"));
    assert_eq!((c.y_min, c.y_max), (None, None), "the vertical axis keeps its automatic bounds");
}

/// Without a `c:scatterStyle` the schema's default, `lineMarker`, applies; a series without a
/// `c:marker` gets the automatic one; bounds on the vertical axis are not the x axis'.
#[test]
fn a_missing_scatter_style_means_line_marker_and_y_bounds_stay_on_y() {
    let p = reimport(&scatter_pptx(), |xml| {
        let xml = xml.replace(r#"<c:scatterStyle val="marker"/>"#, "");
        // The second value axis (axId 50002) is the vertical one.
        replace_nth(
            &xml,
            r#"<c:scaling><c:orientation val="minMax"/></c:scaling>"#,
            r#"<c:scaling><c:orientation val="minMax"/><c:max val="9"/><c:min val="1"/></c:scaling>"#,
            1,
        )
    });
    let c = chart_of(&p);
    assert_eq!(c.scatter_style, ScatterStyle::LineMarker);
    for s in &c.series {
        assert_eq!((s.marker.as_deref(), s.marker_size), (None, None));
        assert!(c.scatter_series_line(s) && c.scatter_series_markers(s));
    }
    assert_eq!((c.x_min, c.x_max), (None, None));
    assert_eq!((c.y_min, c.y_max), (Some(1.0), Some(9.0)));
}

/// The style, markers and x axis survive a save and load, and a second save of the unchanged
/// chart (which keeps the part as it was read).
#[test]
fn scatter_settings_round_trip() {
    let mut chart = Chart::sample(ChartType::Scatter);
    chart.scatter_style = ScatterStyle::SmoothMarker;
    chart.series[0].marker = Some("none".into());
    chart.series[0].line = Some(Line::solid(ColorRef::rgb(deckcraft_color::Rgba::rgb(0, 255, 255)), 2.25));
    chart.series[1].marker = Some("circle".into());
    chart.series[1].marker_size = Some(9.0);
    chart.series[2].line = Some(Line { fill: Some(Fill::None), ..Default::default() });
    chart.x_min = Some(0.5);
    chart.x_max = Some(4.5);
    chart.x_major = Some(0.5);
    chart.x_format = Some("0.0".into());
    let same = |c: &Chart| {
        assert_eq!(c.scatter_style, ScatterStyle::SmoothMarker);
        assert_eq!((c.series[0].marker.as_deref(), c.series[0].marker_size), (Some("none"), None));
        assert_eq!((c.series[1].marker.as_deref(), c.series[1].marker_size), (Some("circle"), Some(9.0)));
        assert!(c.scatter_series_line(&c.series[0]) && !c.scatter_series_line(&c.series[2]), "the series' own lines survive");
        assert_eq!((c.x_min, c.x_max, c.x_major), (Some(0.5), Some(4.5), Some(0.5)));
        assert_eq!(c.x_format.as_deref(), Some("0.0"));
    };
    let once = deckcraft_pptx::import(&deck_pptx(chart)).expect("import");
    same(chart_of(&once));
    let twice = deckcraft_pptx::import(&deckcraft_pptx::export(&once).expect("export")).expect("import");
    same(chart_of(&twice));
}
