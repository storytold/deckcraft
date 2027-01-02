//! A chart series' dashed line (`c:ser/c:spPr/a:ln/a:prstDash`) is read, and an unchanged chart
//! keeps it on saving (#2463).

use std::sync::Arc;

use deckcraft_color::Rgba;
use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType};
use deckcraft_model::style::{ColorRef, Dash, Line, LineCap};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

const DASHED: &str = r#"<a:prstDash val="dash"/>"#;
const CUSTOM: &str = r#"<a:custDash><a:ds d="400000" sp="200000"/></a:custDash>"#;

fn deck(chart: Chart) -> Presentation {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let id = ShapeId(p.alloc_id().expect("id"));
    slide.shapes.push(Shape { id, xfrm: Some(Xfrm::new(40.0, 40.0, 400.0, 300.0)), kind: ShapeKind::Chart(Box::new(chart)), ..Default::default() });
    p.slides.push(Arc::new(slide));
    p
}

fn saved_and_opened(p: &Presentation) -> Presentation {
    deckcraft_pptx::import(&deckcraft_pptx::export(p).expect("export")).expect("import")
}

fn chart_of(p: &Presentation) -> &Chart {
    match &p.slides[0].shapes[0].kind {
        ShapeKind::Chart(c) => c,
        _ => panic!("no chart in the deck"),
    }
}

/// A file whose chart has a dashed line with round caps, a custom dash and a solid line.
fn file_with_dashes(kind: ChartType) -> Presentation {
    let mut chart = Chart::sample(kind);
    for s in &mut chart.series {
        s.line = Some(Line::solid(ColorRef::rgb(Rgba::BLACK), 3.0));
    }
    let mut chart = chart_of(&saved_and_opened(&deck(chart))).clone();
    let xml = chart.raw.take().expect("the chart's XML");
    let xml = xml.replacen("<a:ln ", r#"<a:ln cap="rnd" "#, 1).replacen("</a:ln>", &format!("{DASHED}</a:LN>"), 1);
    chart.raw = Some(xml.replacen("</a:ln>", &format!("{CUSTOM}</a:LN>"), 1).replace("</a:LN>", "</a:ln>"));
    saved_and_opened(&deck(chart))
}

#[test]
fn series_dashes_are_read_and_an_unchanged_chart_keeps_them() {
    for kind in [ChartType::Line, ChartType::LineMarkers, ChartType::Radar] {
        let opened = file_with_dashes(kind);
        let chart = chart_of(&opened);
        let line = |i: usize| chart.series[i].line.as_ref().expect("the series' line");
        assert_eq!((&line(0).dash, line(0).cap), (&Some(Dash::Preset { name: "dash".into() }), Some(LineCap::Round)), "{kind:?}");
        assert_eq!(line(1).dash, Some(Dash::Custom { pattern: vec![(4.0, 2.0)] }), "{kind:?}");
        assert_eq!(line(2).dash, None, "{kind:?}");

        let saved = saved_and_opened(&opened);
        assert_eq!(chart_of(&saved).series, chart.series, "{kind:?}");
        let xml = chart_of(&saved).raw.as_deref().unwrap_or_default();
        assert!(xml.contains(DASHED) && xml.contains(CUSTOM), "{kind:?}: the original chart part is written back");
    }
}

#[test]
fn a_changed_dash_or_cap_is_not_undone_on_saving() {
    let solid = |line: &mut Line| line.dash = Some(Dash::Preset { name: "solid".into() });
    let flat = |line: &mut Line| line.cap = Some(LineCap::Flat);
    let edits: [&dyn Fn(&mut Line); 2] = [&solid, &flat];
    for edit in edits {
        let mut chart = chart_of(&file_with_dashes(ChartType::Line)).clone();
        edit(chart.series[0].line.as_mut().expect("the series' line"));
        let saved = saved_and_opened(&deck(chart));
        let line = chart_of(&saved).series[0].line.as_ref().expect("the series' line");
        assert_eq!((&line.dash, line.cap), (&None, None), "the file's dash with round caps is gone");
    }
}

#[test]
fn a_plot_group_the_reader_skips_gives_no_dashes_to_the_next() {
    let mut chart = chart_of(&file_with_dashes(ChartType::Line)).clone();
    let xml = chart.raw.take().expect("the chart's XML");
    let (start, end) = (xml.find("<c:lineChart>").expect("the lines"), xml.find("</c:lineChart>").expect("their end"));
    let dashed = xml[start..end].replace("<c:lineChart>", "<c:waveChart>") + "</c:waveChart>";
    let solid = xml.replace(DASHED, "").replace(CUSTOM, "");
    chart.raw = Some(solid.replacen("<c:lineChart>", &format!("{dashed}<c:lineChart>"), 1));
    chart.verbatim = true;
    let opened = saved_and_opened(&deck(chart));
    let chart = chart_of(&opened);
    assert!(chart.raw.as_deref().is_some_and(|xml| xml.contains("waveChart")), "the file has the unknown group");
    assert_eq!(chart.series.len(), 3);
    assert!(chart.series.iter().all(|s| s.line.as_ref().is_some_and(|line| line.dash.is_none())), "the drawn lines are solid");
}
