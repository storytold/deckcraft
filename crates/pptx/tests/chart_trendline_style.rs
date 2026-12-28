//! Trendline line styling (`<c:trendline><c:spPr><a:ln>`) is imported from PPTX chart XML,
//! aligned per series and trendline, and preserved across round-trips (#3319).

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
use deckcraft_geom::Xfrm;
use deckcraft_model::chart::{Chart, ChartType, Trendline, TrendlineType};
use deckcraft_model::style::{ColorRef, Dash, Fill, LineCap};
use deckcraft_model::{LayoutType, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn chart_pptx(setup: impl FnOnce(&mut Chart)) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    p.slides.clear();
    let layout = defaults::layout_of_kind(&p, LayoutType::Blank).unwrap_or_default();
    let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
    let mut chart = Chart::sample(ChartType::Line);
    setup(&mut chart);
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Trendline Chart".into(),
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

fn inject_trendline_sppr(xml: &str, idx: usize, sppr: &str) -> String {
    let mut from = 0;
    for k in 0..=idx {
        let Some(rel) = xml[from..].find("<c:trendline>") else {
            panic!("missing trendline #{k} in chart XML: {xml}");
        };
        let pos = from + rel + "<c:trendline>".len();
        if k == idx {
            let mut out = String::with_capacity(xml.len() + sppr.len());
            out.push_str(&xml[..pos]);
            out.push_str(sppr);
            out.push_str(&xml[pos..]);
            return out;
        }
        from = pos;
    }
    unreachable!()
}

#[test]
fn trendline_line_style_imports_per_series_and_round_trips() {
    let bytes = chart_pptx(|c| {
        c.series[0].trendlines = vec![
            Trendline { kind: TrendlineType::Linear, name: Some("Styled".into()), ..Default::default() },
            Trendline { kind: TrendlineType::Linear, name: Some("Hidden".into()), ..Default::default() },
        ];
        if let Some(s1) = c.series.get_mut(1) {
            s1.trendlines = vec![Trendline { kind: TrendlineType::Linear, name: Some("SecondSeries".into()), ..Default::default() }];
        }
    });
    let styled_sppr = r#"<c:spPr><a:ln w="19050"><a:solidFill><a:srgbClr val="DC4A3D"/></a:solidFill><a:prstDash val="dash"/></a:ln></c:spPr>"#;
    let hidden_sppr = r#"<c:spPr><a:ln><a:noFill/></a:ln></c:spPr>"#;
    let s1_sppr = r#"<c:spPr><a:ln w="12700"><a:solidFill><a:srgbClr val="00AA55"/></a:solidFill></a:ln></c:spPr>"#;
    let patched = patch_chart_xml(&bytes, |xml| {
        let xml = inject_trendline_sppr(xml, 2, s1_sppr);
        let xml = inject_trendline_sppr(&xml, 1, hidden_sppr);
        inject_trendline_sppr(&xml, 0, styled_sppr)
    });
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let c = chart_of(&imported);

    let t0 = c.series[0].trendlines[0].line.as_ref().expect("first trendline line");
    assert_eq!(t0.width, Some(1.5));
    assert_eq!(t0.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xDC, 0x4A, 0x3D)))));
    assert_eq!(t0.dash, Some(Dash::Preset { name: "dash".into() }));

    let t1 = c.series[0].trendlines[1].line.as_ref().expect("second trendline line");
    assert_eq!(t1.fill, Some(Fill::None));

    if let Some(s1) = c.series.get(1) {
        let s1_t0 = s1.trendlines[0].line.as_ref().expect("second series trendline line");
        assert_eq!(s1_t0.width, Some(1.0));
        assert_eq!(s1_t0.fill, Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x00, 0xAA, 0x55)))));
    }

    let reexported = deckcraft_pptx::export(&imported).expect("re-export");
    let reimported = deckcraft_pptx::import(&reexported).expect("re-import");
    assert_eq!(chart_of(&reimported).series[0].trendlines[0].line.as_ref(), Some(t0));
    assert_eq!(chart_of(&reimported).series[0].trendlines[1].line.as_ref(), Some(t1));
}

#[test]
fn trendline_preserves_props_on_bad_color_and_keeps_color_transforms() {
    let bytes = chart_pptx(|c| {
        c.series[0].trendlines = vec![
            Trendline { kind: TrendlineType::Linear, name: Some("BadColor".into()), ..Default::default() },
            Trendline { kind: TrendlineType::Linear, name: Some("SchemeMods".into()), ..Default::default() },
        ];
    });
    let bad_color =
        r#"<c:spPr><a:ln w="19050" cap="rnd"><a:solidFill><a:srgbClr val="zz0000"/></a:solidFill><a:prstDash val="dash"/></a:ln></c:spPr>"#;
    let scheme_mods = r#"<c:spPr><a:ln w="12700"><a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/><a:alphaMod val="60000"/></a:schemeClr></a:solidFill><a:custDash><a:ds d="400000" sp="200000"/></a:custDash></a:ln></c:spPr>"#;
    let patched = patch_chart_xml(&bytes, |xml| {
        let xml = inject_trendline_sppr(xml, 1, scheme_mods);
        inject_trendline_sppr(&xml, 0, bad_color)
    });
    let imported = deckcraft_pptx::import(&patched).expect("import");
    let c = chart_of(&imported);

    let t0 = c.series[0].trendlines[0].line.as_ref().expect("bad-color trendline keeps props");
    assert_eq!(t0.width, Some(1.5));
    assert_eq!(t0.cap, Some(LineCap::Round));
    assert_eq!(t0.dash, Some(Dash::Preset { name: "dash".into() }));
    assert_eq!(t0.fill, None);

    let t1 = c.series[0].trendlines[1].line.as_ref().expect("scheme-transform trendline");
    assert_eq!(
        t1.fill,
        Some(Fill::solid(ColorRef::scheme(SchemeSlot::Accent1).with(ColorTransform::LumMod(50_000)).with(ColorTransform::AlphaMod(60_000))))
    );
    assert_eq!(t1.dash, Some(Dash::Custom { pattern: vec![(4.0, 2.0)] }));
}
