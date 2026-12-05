//! Owned corpus: text effects, body layout, theme effects, fills, bevels and connectors.
//! Open → save → reopen, twice, and compare the model.

use std::sync::Arc;

use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{ColorRef, Dash, Effects, Fill, Glow, Gradient, GradientShape, GradientStop, Line, PatternFill, Reflection, Shadow};
use deckcraft_model::text::{Align, AutoFit, BodyProps, ParaProps, Paragraph, Run, RunProps, Spacing, TabStop, TextBody, TextDir};
use deckcraft_model::{Geom, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn shape(p: &mut Presentation, name: &str, x: f64, y: f64, w: f64, h: f64) -> Shape {
    Shape { id: ShapeId(p.alloc_id().expect("id")), name: name.into(), xfrm: Some(Xfrm::new(x, y, w, h)), ..Default::default() }
}

fn shadow(inner: bool, dir: f64) -> Shadow {
    Shadow {
        color: ColorRef::rgb(if inner { Rgba::rgb(0, 0, 80) } else { Rgba::BLACK }).with(ColorTransform::Alpha(50_000)),
        blur: if inner { 4.0 } else { 8.0 },
        dist: if inner { 2.0 } else { 5.0 },
        dir,
        inner,
        sx: if inner { 1.0 } else { 0.5 },
        sy: 1.0,
        kx: 0.0,
        ky: if inner { 0.0 } else { 15.0 },
        align: if inner { String::new() } else { "ctr".into() },
        rotate_with_shape: inner,
    }
}

fn glow() -> Glow {
    Glow { color: ColorRef::scheme(SchemeSlot::Accent3), radius: 10.0 }
}

fn reflection() -> Reflection {
    Reflection { blur: 2.0, start_alpha: 0.5, end_alpha: 0.0, end_pos: 0.75, dist: 6.0, ..Default::default() }
}

fn gradient(angle: f64) -> Fill {
    Fill::Gradient(Gradient {
        stops: vec![
            GradientStop { pos: 0.0, color: ColorRef::rgb(Rgba::rgb(255, 80, 0)) },
            GradientStop { pos: 1.0, color: ColorRef::scheme(SchemeSlot::Accent1) },
        ],
        shape: GradientShape::Linear { angle, scaled: true },
        rotate_with_shape: true,
        tile: [0.0; 4],
        flip: None,
    })
}

fn styled_run() -> RunProps {
    RunProps {
        fill: Some(gradient(20.0)),
        outline: Some(Line { dash: Some(Dash::Preset { name: "dash".into() }), ..Line::solid(ColorRef::rgb(Rgba::rgb(0, 40, 80)), 1.5) }),
        shadow: Some(shadow(false, 135.0)),
        inner_shadow: Some(shadow(true, 45.0)),
        glow: Some(glow()),
        reflection: Some(reflection()),
        soft_edge: Some(4.0),
        ..Default::default()
    }
}

fn style_deck() -> Presentation {
    let mut p = defaults::new_presentation(None);
    let master = Arc::make_mut(p.masters.first_mut().expect("master"));
    master.theme.format.effects[0] = Effects {
        glow: Some(glow()),
        reflection: Some(reflection()),
        // Preset only: no kept `scene3d`/`sp3d`. A save must still write the bevel.
        bevel: Some("circle".into()),
        ..Default::default()
    };

    let layout = defaults::layout_of_kind(&p, deckcraft_model::LayoutType::Blank).unwrap_or_default();
    let mut s = defaults::new_slide(&mut p, layout).expect("slide");

    let mut word = shape(&mut p, "Styled text", 40.0, 40.0, 400.0, 180.0);
    word.text = Some(TextBody {
        body: BodyProps {
            autofit: Some(AutoFit::Shrink { font_scale: Some(0.8), line_reduction: 0.2 }),
            columns: Some(2),
            col_spacing: Some(12.0),
            vert: Some(TextDir::Vertical270),
            rtl_col: Some(true),
            ..Default::default()
        },
        paragraphs: vec![Paragraph {
            props: ParaProps {
                align: Some(Align::Right),
                rtl: Some(true),
                line_spacing: Some(Spacing::Pct(1.5)),
                space_before: Some(Spacing::Pts(6.0)),
                tabs: Some(vec![
                    TabStop { pos: 36.0, align: "l".into() },
                    TabStop { pos: 72.0, align: "ctr".into() },
                    TabStop { pos: 108.0, align: "r".into() },
                    TabStop { pos: 144.0, align: "dec".into() },
                ]),
                ..Default::default()
            },
            runs: vec![Run::with("Gradient glow", styled_run())],
            ..Default::default()
        }],
        ..Default::default()
    });

    let mut path = shape(&mut p, "Path gradient", 40.0, 260.0, 140.0, 100.0);
    path.fill = Some(Fill::Gradient(Gradient {
        stops: vec![
            GradientStop { pos: 0.0, color: ColorRef::rgb(Rgba::rgb(10, 20, 30)) },
            GradientStop { pos: 0.5, color: ColorRef::scheme(SchemeSlot::Accent5) },
            GradientStop { pos: 1.0, color: ColorRef::rgb(Rgba::rgb(240, 240, 240)) },
        ],
        shape: GradientShape::Path { path: "circle".into(), focus: [0.2, 0.2, 0.2, 0.2] },
        rotate_with_shape: false,
        tile: [0.0; 4],
        flip: None,
    }));

    let mut patt = shape(&mut p, "Pattern", 200.0, 260.0, 120.0, 80.0);
    patt.fill =
        Some(Fill::Pattern(PatternFill { preset: "smCheck".into(), fg: ColorRef::scheme(SchemeSlot::Accent4), bg: ColorRef::rgb(Rgba::WHITE) }));

    let mut named = shape(&mut p, "Bevel preset", 460.0, 260.0, 80.0, 60.0);
    named.effects = Some(Effects { bevel: Some("relaxedInset".into()), ..Default::default() });

    let mut bevel = shape(&mut p, "Bevel", 340.0, 260.0, 100.0, 80.0);
    bevel.effects = Some(Effects {
        raw3d: Some(
            "<a:scene3d><a:camera prst=\"orthographicFront\"><a:rot lat=\"0\" lon=\"0\" rev=\"0\"/></a:camera><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d><a:sp3d><a:bevelT w=\"63500\" h=\"25400\" prst=\"angle\"/></a:sp3d>"
                .into(),
        ),
        ..Default::default()
    });

    let left = shape(&mut p, "Left", 40.0, 400.0, 80.0, 40.0);
    let right = shape(&mut p, "Right", 240.0, 400.0, 80.0, 40.0);
    let (left_id, right_id) = (left.id, right.id);
    let mut cx = shape(&mut p, "Connector", 120.0, 420.0, 120.0, 0.0);
    cx.kind = ShapeKind::Connector { start: Some((left_id, 3)), end: Some((right_id, 1)) };
    cx.geom = Geom::preset("straightConnector1");
    cx.line = Some(Line::solid(ColorRef::scheme(SchemeSlot::Tx1), 1.5));

    s.shapes.extend([word, path, patt, named, bevel, left, right, cx]);
    p.slides.push(Arc::new(s));
    p
}

fn round(p: &Presentation) -> Presentation {
    let bytes = deckcraft_pptx::export(p).expect("export");
    deckcraft_pptx::import(&bytes).expect("import")
}

fn by_name<'a>(p: &'a Presentation, name: &str) -> &'a Shape {
    p.slides.iter().flat_map(|s| &s.shapes).find(|s| s.name == name).unwrap_or_else(|| panic!("missing {name}"))
}

fn run_of(p: &Presentation) -> &RunProps {
    &by_name(p, "Styled text").text.as_ref().expect("text").paragraphs[0].runs[0].props
}

#[test]
fn style_kinds_round_trip() {
    let p = style_deck();
    let once = round(&p);
    let twice = round(&once);

    let body = &by_name(&once, "Styled text").text.as_ref().expect("text").body;
    assert_eq!(body.autofit, Some(AutoFit::Shrink { font_scale: Some(0.8), line_reduction: 0.2 }));
    assert_eq!(body.columns, Some(2));
    assert_eq!(body.col_spacing, Some(12.0));
    assert_eq!(body.vert, Some(TextDir::Vertical270));
    assert_eq!(body.rtl_col, Some(true));
    let para = &by_name(&once, "Styled text").text.as_ref().expect("text").paragraphs[0].props;
    assert_eq!(para.rtl, Some(true));
    assert_eq!(para.align, Some(Align::Right));
    assert_eq!(para.line_spacing, Some(Spacing::Pct(1.5)));
    assert_eq!(para.space_before, Some(Spacing::Pts(6.0)));
    assert_eq!(
        para.tabs.as_deref(),
        Some(
            [
                TabStop { pos: 36.0, align: "l".into() },
                TabStop { pos: 72.0, align: "ctr".into() },
                TabStop { pos: 108.0, align: "r".into() },
                TabStop { pos: 144.0, align: "dec".into() },
            ]
            .as_slice()
        )
    );
    text_run_effects_survive(&p, &once, &twice);
    theme_and_bevel_survive(&once, &twice);
    connector_glue_survives(&p, &once, &twice);
}

fn text_run_effects_survive(p: &Presentation, once: &Presentation, twice: &Presentation) {
    let got = run_of(once);
    let expect = run_of(p);
    assert_eq!(got.fill, expect.fill, "text gradient");
    assert_eq!(got.outline, expect.outline, "text outline");
    assert_eq!(got.shadow, expect.shadow, "text shadow");
    assert_eq!(got.glow, expect.glow, "text glow");
    assert_eq!(got.inner_shadow, expect.inner_shadow, "text inner shadow");
    assert_eq!(got.reflection, expect.reflection, "text reflection");
    assert_eq!(got.soft_edge, expect.soft_edge, "text soft edge");
    assert_eq!(run_of(twice), run_of(once));
    assert_eq!(
        by_name(twice, "Styled text").text.as_ref().map(|t| (&t.body, &t.paragraphs[0].props)),
        by_name(once, "Styled text").text.as_ref().map(|t| (&t.body, &t.paragraphs[0].props))
    );

    assert_eq!(by_name(once, "Path gradient").fill, by_name(p, "Path gradient").fill);
    assert_eq!(by_name(once, "Pattern").fill, by_name(p, "Pattern").fill);
    assert_eq!(by_name(twice, "Path gradient").fill, by_name(once, "Path gradient").fill);
    assert_eq!(by_name(twice, "Pattern").fill, by_name(once, "Pattern").fill);
}

fn theme_and_bevel_survive(once: &Presentation, twice: &Presentation) {
    let theme = &once.masters[0].theme.format.effects[0];
    assert_eq!(theme.glow, Some(glow()));
    assert_eq!(theme.reflection, Some(reflection()));
    assert_eq!(theme.bevel.as_deref(), Some("circle"), "theme bevel preset");
    let theme2 = &twice.masters[0].theme.format.effects[0];
    assert_eq!(theme2.glow, theme.glow);
    assert_eq!(theme2.reflection, theme.reflection);
    assert_eq!(theme2.bevel, theme.bevel);
    assert_eq!(theme2.raw3d, theme.raw3d);

    let named = by_name(once, "Bevel preset").effects.as_ref().expect("effects");
    assert_eq!(named.bevel.as_deref(), Some("relaxedInset"));
    assert!(named.raw3d.as_deref().unwrap_or("").contains("relaxedInset"));
    assert_eq!(by_name(twice, "Bevel preset").effects.as_ref().and_then(|e| e.bevel.as_deref()), Some("relaxedInset"));

    let bevel = by_name(once, "Bevel").effects.as_ref().expect("effects");
    assert_eq!(bevel.bevel.as_deref(), Some("angle"));
    let raw = bevel.raw3d.as_deref().unwrap_or("");
    assert!(raw.contains("bevelT") && raw.contains("angle") && raw.contains("scene3d"), "{raw}");
    assert_eq!(by_name(twice, "Bevel").effects.as_ref().and_then(|e| e.raw3d.as_deref()), Some(raw));
}

#[test]
fn text_and_group_3d_survive() {
    let text_3d =
        "<a:scene3d><a:camera prst=\"orthographicFront\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d><a:sp3d extrusionH=\"12700\"/>";
    let flat_tx = "<a:scene3d><a:camera prst=\"orthographicFront\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d><a:flatTx z=\"0\"/>";
    let mut p3 = defaults::new_presentation(None);
    let mut sh = shape(&mut p3, "Text3D", 10.0, 10.0, 100.0, 40.0);
    sh.text = Some(TextBody {
        body: BodyProps { raw3d: Some(text_3d.into()), ..Default::default() },
        paragraphs: vec![Paragraph::new("3D Text")],
        ..Default::default()
    });
    let mut sh_flat = shape(&mut p3, "FlatTx3D", 10.0, 55.0, 100.0, 40.0);
    sh_flat.text = Some(TextBody {
        body: BodyProps { raw3d: Some(flat_tx.into()), ..Default::default() },
        paragraphs: vec![Paragraph::new("Flat Text")],
        ..Default::default()
    });
    let grp_3d = "<a:scene3d><a:camera prst=\"isometricTopUp\"/><a:lightRig rig=\"threePt\" dir=\"t\"/></a:scene3d>";
    let mut grp = shape(&mut p3, "Group3D", 10.0, 60.0, 100.0, 80.0);
    grp.effects = Some(Effects { raw3d: Some(grp_3d.into()), ..Default::default() });
    grp.kind = ShapeKind::Group { children: vec![sh, sh_flat], child: Xfrm::new(10.0, 10.0, 100.0, 80.0) };
    let layout = defaults::layout_of_kind(&p3, deckcraft_model::LayoutType::Blank).unwrap_or_default();
    let mut s3 = defaults::new_slide(&mut p3, layout).expect("slide");
    s3.shapes.push(grp);
    p3.slides.push(Arc::new(s3));

    let bytes = deckcraft_pptx::export(&p3).expect("export");
    let slide_xml = {
        use std::io::Read;
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).expect("zip");
        let mut s = String::new();
        z.by_name("ppt/slides/slide2.xml").expect("slide2").read_to_string(&mut s).expect("utf8");
        s
    };
    assert!(!slide_xml.contains("<a:effectLst/>"), "Group3D with only raw3d must not emit empty effectLst: {slide_xml}");
    assert!(slide_xml.contains("<a:flatTx z=\"0\"/>"), "{slide_xml}");

    let r3 = deckcraft_pptx::import(&bytes).expect("import");
    let r3_twice = round(&r3);
    let g3 = by_name(&r3, "Group3D");
    let g3_raw = g3.effects.as_ref().and_then(|e| e.raw3d.as_deref()).unwrap_or("");
    let t3_raw = g3.children()[0].text.as_ref().and_then(|t| t.body.raw3d.as_deref()).unwrap_or("");
    let flat_raw = g3.children()[1].text.as_ref().and_then(|t| t.body.raw3d.as_deref()).unwrap_or("");
    assert!(g3_raw.contains("isometricTopUp"), "{g3_raw}");
    assert!(t3_raw.contains("orthographicFront") && t3_raw.contains("extrusionH=\"12700\""), "{t3_raw}");
    assert!(flat_raw.contains("flatTx"), "{flat_raw}");
    assert_eq!(by_name(&r3_twice, "Group3D").effects.as_ref().and_then(|e| e.raw3d.as_deref()), Some(g3_raw));
    assert_eq!(by_name(&r3_twice, "Group3D").children()[0].text.as_ref().and_then(|t| t.body.raw3d.as_deref()), Some(t3_raw));
    assert_eq!(by_name(&r3_twice, "Group3D").children()[1].text.as_ref().and_then(|t| t.body.raw3d.as_deref()), Some(flat_raw));

    // BodyProps::inherit propagates parent raw3d only when child raw3d is None.
    let parent_body = BodyProps { raw3d: Some(text_3d.into()), ..Default::default() };
    let mut child_body = BodyProps::default();
    child_body.inherit(&parent_body);
    assert_eq!(child_body.raw3d.as_deref(), Some(text_3d));
    let mut override_body = BodyProps { raw3d: Some(flat_tx.into()), ..Default::default() };
    override_body.inherit(&parent_body);
    assert_eq!(override_body.raw3d.as_deref(), Some(flat_tx));
}

fn connector_glue_survives(p: &Presentation, once: &Presentation, twice: &Presentation) {
    let c = by_name(once, "Connector");
    assert!(matches!(c.kind, ShapeKind::Connector { start: Some((s, 3)), end: Some((e, 1)) } if s == left_of(p) && e == right_of(p)), "{:?}", c.kind);
    assert_eq!(c.line, by_name(p, "Connector").line);
    assert_eq!(c.geom, by_name(p, "Connector").geom);
    assert_eq!(by_name(twice, "Connector").kind, c.kind);
}

fn left_of(p: &Presentation) -> ShapeId {
    by_name(p, "Left").id
}
fn right_of(p: &Presentation) -> ShapeId {
    by_name(p, "Right").id
}

/// Return a copy of the `.pptx` archive `bytes` with `entry_name` rewritten by `f`.
fn rewrite_zip_entry(bytes: &[u8], entry_name: &str, f: impl Fn(&str) -> String) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    let mut r = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for i in 0..r.len() {
            let mut file = r.by_index(i).unwrap();
            let name = file.name().to_string();
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).unwrap();
            w.start_file(&name, opts).unwrap();
            if name == entry_name {
                let text = String::from_utf8(buf).unwrap();
                w.write_all(f(&text).as_bytes()).unwrap();
            } else {
                w.write_all(&buf).unwrap();
            }
        }
        w.finish().unwrap();
    }
    out.into_inner()
}

#[test]
fn svg_only_blip_without_primary_embed_falls_back_to_svg_blip() {
    let mut pres = defaults::new_presentation(None);
    let png = pres.add_media("img.png", "image/png", vec![137, 80, 78, 71, 13, 10, 26, 10]).unwrap();
    let svg = pres.add_media("img.svg", "image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).unwrap();
    let mut sh = shape(&mut pres, "Picture 1", 50.0, 50.0, 100.0, 100.0);
    sh.kind = ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media: png, svg_media: Some(svg), ..Default::default() } };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(sh);
    let out = deckcraft_pptx::export(&pres).unwrap();
    let svg_only = rewrite_zip_entry(&out, "ppt/slides/slide1.xml", |xml| xml.replace(r#"<a:blip r:embed="rId2">"#, "<a:blip>"));
    let back = deckcraft_pptx::import(&svg_only).unwrap();
    let pf = back.slides[0]
        .shapes
        .iter()
        .find_map(|s| match &s.kind {
            ShapeKind::Picture { fill } => Some(fill),
            _ => None,
        })
        .expect("Picture");
    assert!(pf.svg_media.is_some());
    assert_eq!(Some(pf.media), pf.svg_media);

    let roundtripped = deckcraft_pptx::import(&deckcraft_pptx::export(&back).unwrap()).unwrap();
    let pf2 = roundtripped.slides[0]
        .shapes
        .iter()
        .find_map(|s| match &s.kind {
            ShapeKind::Picture { fill } => Some(fill),
            _ => None,
        })
        .expect("Picture after round-trip");
    assert!(pf2.svg_media.is_some());
    assert_eq!(Some(pf2.media), pf2.svg_media);
}

#[test]
fn linked_svg_companion_and_hyperlink_use_text_color_round_trip() {
    use deckcraft_model::MediaItem;
    use deckcraft_model::text::{Action, Hyperlink, Run, RunKind};

    let mut pres = defaults::new_presentation(None);
    let png = pres.add_media("img.png", "image/png", vec![137, 80, 78, 71, 13, 10, 26, 10]).unwrap();
    let svg_id = deckcraft_model::MediaId(pres.alloc_id().unwrap());
    pres.media.push(MediaItem {
        id: svg_id,
        name: "linked.svg".into(),
        content_type: "image/svg+xml".into(),
        data: Arc::new(Vec::new()),
        link: Some("https://example.com/linked.svg".into()),
    });

    let mut pic = shape(&mut pres, "LinkedSvgPic", 50.0, 50.0, 100.0, 100.0);
    pic.kind = ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media: png, svg_media: Some(svg_id), ..Default::default() } };
    pic.click = Some(Hyperlink {
        action: Action::Url { url: "https://example.com/shape".into() },
        tooltip: String::new(),
        highlight_click: false,
        use_text_color: true,
        sound: None,
        stop_sound: false,
        zoom_return: None,
    });

    let mut txt = shape(&mut pres, "LinkedText", 50.0, 180.0, 200.0, 60.0);
    txt.text = Some(TextBody {
        paragraphs: vec![Paragraph {
            runs: vec![Run {
                text: "Click".into(),
                props: RunProps {
                    link: Some(Hyperlink {
                        action: Action::Url { url: "https://example.com/run".into() },
                        tooltip: String::new(),
                        highlight_click: false,
                        use_text_color: true,
                        sound: None,
                        stop_sound: false,
                        zoom_return: None,
                    }),
                    ..Default::default()
                },
                kind: RunKind::Text,
            }],
            ..Default::default()
        }],
        ..Default::default()
    });

    let s0 = Arc::make_mut(&mut pres.slides[0]);
    s0.shapes.push(pic);
    s0.shapes.push(txt);

    let out = deckcraft_pptx::export(&pres).unwrap();
    let slide_xml = {
        use std::io::Read;
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&out)).expect("zip");
        let mut s = String::new();
        z.by_name("ppt/slides/slide1.xml").expect("slide1").read_to_string(&mut s).expect("utf8");
        s
    };
    assert!(
        slide_xml.contains(r#"<ahyp:hlinkClr xmlns:ahyp="http://schemas.microsoft.com/office/drawing/2018/hyperlinkcolor" val="tx"/>"#),
        "{slide_xml}"
    );
    assert!(slide_xml.contains(r#"<asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:link="#), "{slide_xml}");

    let back = deckcraft_pptx::import(&out).unwrap();
    let back_pic = by_name(&back, "LinkedSvgPic");
    let ShapeKind::Picture { fill } = &back_pic.kind else { panic!("expected Picture") };
    assert_ne!(Some(fill.media), fill.svg_media, "raster and linked SVG must keep distinct MediaIds");
    let svg_item = back.media.iter().find(|m| Some(m.id) == fill.svg_media).expect("linked svg media item");
    assert_eq!(svg_item.link.as_deref(), Some("https://example.com/linked.svg"));
    assert!(back_pic.click.as_ref().expect("shape click").use_text_color);

    let back_txt = by_name(&back, "LinkedText");
    let run_link = back_txt.text.as_ref().unwrap().paragraphs[0].runs[0].props.link.as_ref().expect("run link");
    assert!(run_link.use_text_color);
}

#[test]
fn group_and_graphic_frame_hyperlink_colors_round_trip() {
    use std::io::{Cursor, Read};

    use craft_xml::Local;
    use deckcraft_model::chart::{Chart, ChartType};
    use deckcraft_model::text::{Action, Hyperlink};

    let link = |target, use_text_color| Hyperlink {
        action: Action::Url { url: format!("https://example.com/{target}") },
        tooltip: String::new(),
        highlight_click: false,
        use_text_color,
        sound: None,
        stop_sound: false,
        zoom_return: None,
    };
    let mut pres = defaults::new_presentation(None);
    let mut child = shape(&mut pres, "Group member", 0.0, 0.0, 100.0, 60.0);
    child.click = Some(link("child", false));
    let mut group = shape(&mut pres, "Linked group", 20.0, 20.0, 100.0, 60.0);
    group.kind = ShapeKind::Group { children: vec![child], child: Xfrm::new(0.0, 0.0, 100.0, 60.0) };
    group.click = Some(link("group", true));
    group.hover = Some(link("group-hover", false));
    let charts = [(ChartType::Pie, "Linked chart"), (ChartType::Waterfall, "Linked ChartEx")];
    Arc::make_mut(&mut pres.slides[0]).shapes.push(group);
    for (kind, name) in charts {
        let mut chart = shape(&mut pres, name, 150.0, 100.0, 400.0, 300.0);
        chart.kind = ShapeKind::Chart(Box::new(Chart::sample(kind)));
        chart.click = Some(link("chart", true));
        chart.hover = Some(link("chart-hover", true));
        Arc::make_mut(&mut pres.slides[0]).shapes.push(chart);
    }

    // A model round trip alone would not detect a missing extension in the fallback.
    let pptx = deckcraft_pptx::export(&pres).expect("export");
    let mut zip = zip::ZipArchive::new(Cursor::new(&pptx)).expect("pptx zip");
    let mut xml = Vec::new();
    zip.by_name("ppt/slides/slide1.xml").expect("slide").read_to_end(&mut xml).expect("slide XML");
    let slide = craft_drawingml::xmlx::parse(&xml).expect("parse slide");
    let alternate = slide.path(&[Local("cSld"), Local("spTree"), Local("AlternateContent")]).expect("ChartEx alternate content");
    for branch in ["Choice", "Fallback"] {
        let props = alternate.path(&[Local(branch), Local("graphicFrame"), Local("nvGraphicFramePr"), Local("cNvPr")]).expect(branch);
        for tag in ["hlinkClick", "hlinkHover"] {
            let color = props.path(&[Local(tag), Local("extLst"), Local("ext"), Local("hlinkClr")]);
            assert_eq!(color.and_then(|el| el.attr_local("val")), Some("tx"), "{branch} {tag}");
        }
    }

    let back = deckcraft_pptx::import(&pptx).expect("import");
    let group = by_name(&back, "Linked group");
    assert_eq!(group.click, Some(link("group", true)));
    assert_eq!(group.hover, Some(link("group-hover", false)));
    let ShapeKind::Group { children, .. } = &group.kind else { panic!("expected group") };
    assert_eq!(children[0].click, Some(link("child", false)));
    for (kind, name) in charts {
        let chart = by_name(&back, name);
        assert!(matches!(&chart.kind, ShapeKind::Chart(c) if c.kind == kind));
        assert_eq!(chart.click, Some(link("chart", true)));
        assert_eq!(chart.hover, Some(link("chart-hover", true)));
    }
}

#[test]
fn paragraph_build_without_bld_lst_still_folds_into_by_paragraph() {
    use deckcraft_model::anim::{AnimClass, AnimStart, Animation, TextBuild};
    let mut pres = defaults::new_presentation(None);
    let mut sh = shape(&mut pres, "Title 1", 50.0, 50.0, 400.0, 200.0);
    let shape_id = sh.id;
    sh.text = Some(TextBody { paragraphs: vec![Paragraph::new("First"), Paragraph::new("Second")], ..Default::default() });
    let s0 = Arc::make_mut(&mut pres.slides[0]);
    s0.shapes.push(sh);
    s0.animations.push(Animation {
        shape: shape_id,
        class: AnimClass::Entrance,
        effect: "fade".into(),
        start: AnimStart::OnClick,
        duration_ms: 500,
        text_build: TextBuild::ByParagraph,
        ..Default::default()
    });
    let bytes = deckcraft_pptx::export(&pres).unwrap();
    let without_bld = rewrite_zip_entry(&bytes, "ppt/slides/slide1.xml", |xml| {
        let start = xml.find("<p:bldLst>").expect("bldLst");
        let end = xml.find("</p:bldLst>").expect("/bldLst") + "</p:bldLst>".len();
        format!("{}{}", &xml[..start], &xml[end..])
    });
    let back = deckcraft_pptx::import(&without_bld).unwrap();
    assert_eq!(back.slides[0].animations.len(), 1);
    assert_eq!(back.slides[0].animations[0].text_build, TextBuild::ByParagraph);

    // Explicit bldP build="p" folds non-500ms After Previous builds, while without bldLst an 800ms
    // After Previous run stays separate so playback does not alter its 800ms stagger to 500ms.
    let mut pres_after = pres.clone();
    let s_after = Arc::make_mut(&mut pres_after.slides[0]);
    s_after.animations[0].start = AnimStart::AfterPrevious;
    s_after.animations[0].duration_ms = 800;
    let bytes_after = deckcraft_pptx::export(&pres_after).unwrap();
    let back_explicit_after = deckcraft_pptx::import(&bytes_after).unwrap();
    assert_eq!(back_explicit_after.slides[0].animations.len(), 1);
    assert_eq!(back_explicit_after.slides[0].animations[0].text_build, TextBuild::ByParagraph);
    assert_eq!(back_explicit_after.slides[0].animations[0].duration_ms, 800);

    let without_bld_after = rewrite_zip_entry(&bytes_after, "ppt/slides/slide1.xml", |xml| {
        let start = xml.find("<p:bldLst>").expect("bldLst");
        let end = xml.find("</p:bldLst>").expect("/bldLst") + "</p:bldLst>".len();
        format!("{}{}", &xml[..start], &xml[end..])
    });
    let back_after = deckcraft_pptx::import(&without_bld_after).unwrap();
    assert_eq!(back_after.slides[0].animations.len(), 2);
    assert!(back_after.slides[0].animations.iter().all(|a| a.text_build == TextBuild::default()));
    // Explicit bldP with build!="p" (e.g. build="cust") opts out of folding.
    let custom_bld = rewrite_zip_entry(&bytes, "ppt/slides/slide1.xml", |xml| xml.replace(r#"build="p""#, r#"build="cust""#));
    let back_cust = deckcraft_pptx::import(&custom_bld).unwrap();
    assert_eq!(back_cust.slides[0].animations.len(), 2);
    assert!(back_cust.slides[0].animations.iter().all(|a| a.text_build == TextBuild::default()));

    // Without bldLst, an AfterPrevious second paragraph whose parent container delay (1000ms)
    // disagrees with the 500ms first paragraph span must not fold into a 500ms build.
    let mut pres_with = pres.clone();
    Arc::make_mut(&mut pres_with.slides[0]).animations[0].start = AnimStart::WithPrevious;
    let bytes_with = deckcraft_pptx::export(&pres_with).unwrap();
    let mismatched_offset = rewrite_zip_entry(&bytes_with, "ppt/slides/slide1.xml", |xml| {
        let start = xml.find("<p:bldLst>").expect("bldLst");
        let end = xml.find("</p:bldLst>").expect("/bldLst") + "</p:bldLst>".len();
        let stripped = format!("{}{}", &xml[..start], &xml[end..]);
        stripped.replacen(r#"<p:cond delay="500"/>"#, r#"<p:cond delay="1000"/>"#, 1)
    });
    let back_mismatch = deckcraft_pptx::import(&mismatched_offset).unwrap();
    assert_eq!(back_mismatch.slides[0].animations.len(), 2);
    assert!(back_mismatch.slides[0].animations.iter().all(|a| a.text_build == TextBuild::default()));
}
