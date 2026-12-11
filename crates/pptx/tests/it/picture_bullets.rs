//! Original synthetic text and solid PNG markers exercise PPTX import through slide rendering.

use std::{io::Cursor, sync::Arc};

use deckcraft_engine::render::{ParaState, RenderOpts, ShapeState, place_slide, render_slide};
use deckcraft_geom::Xfrm;
use deckcraft_model::text::{BodyProps, Bullet, ParaProps, Paragraph, Run, RunProps, TextBody};
use deckcraft_model::{Presentation, Shape, ShapeId};

fn marker_png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let image = if alpha == 255 {
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([230, 16, 160])))
    } else {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([230, 16, 160, alpha])))
    };
    image.write_to(&mut out, image::ImageFormat::Png).expect("marker PNG");
    out.into_inner()
}

fn paragraph(text: &str, bullet: Bullet, size: f64) -> Paragraph {
    Paragraph {
        props: ParaProps { bullet: Some(bullet), bullet_size: Some(size), margin_left: Some(54.0), indent: Some(-54.0), ..Default::default() },
        runs: vec![Run::with(text, RunProps { size: Some(28.0), ..Default::default() })],
        ..Default::default()
    }
}

#[test]
fn picture_bullets_render_and_keep_hanging_indents_after_pptx_reopen() {
    let standard_bytes = marker_png(18, 12, 255);
    let wide_bytes = marker_png(48, 12, 255);
    let mut original = Presentation::default();
    let standard = original.add_media("marker.png", "image/png", standard_bytes.clone()).expect("marker");
    let wide = original.add_media("wide.png", "image/png", wide_bytes.clone()).expect("wide marker");
    let id = ShapeId(original.alloc_id().expect("shape id"));
    let body = TextBody {
        body: BodyProps { wrap: Some(true), ..Default::default() },
        paragraphs: vec![
            paragraph("Picture marker with enough words to wrap onto a continuation line", Bullet::Picture { media: standard }, 1.0),
            paragraph("Half size", Bullet::Picture { media: standard }, 0.5),
            paragraph("Wide marker", Bullet::Picture { media: wide }, 1.0),
            paragraph("Character control", Bullet::Char { char: "•".into() }, 1.0),
            paragraph("Numbering control", Bullet::AutoNum { scheme: "arabicPeriod".into(), start_at: 3 }, 1.0),
        ],
        ..Default::default()
    };
    Arc::make_mut(&mut original.slides[0]).shapes =
        vec![Shape { id, name: "Bullet controls".into(), xfrm: Some(Xfrm::new(100.0, 60.0, 430.0, 390.0)), text: Some(body), ..Default::default() }];
    let reopen = |p: &Presentation| deckcraft_pptx::import(&deckcraft_pptx::export(p).expect("export")).expect("reopen");
    let deck = reopen(&reopen(&original));
    let text = place_slide(&deck, 0);
    let placed = text.texts.iter().find(|t| t.body.paragraphs.len() == 5).expect("bullet controls");
    let layout = &placed.layout;
    let [full, half, wide] = layout.picture_bullets.as_slice() else { panic!("expected the three embedded markers") };
    assert_eq!((full.para, half.para, wide.para), (0, 1, 2));
    assert_eq!(full.data.as_slice(), standard_bytes.as_slice());
    assert_eq!(half.data.as_slice(), standard_bytes.as_slice());
    assert_eq!(wide.data.as_slice(), wide_bytes.as_slice());
    assert!((full.bounds.height() - 2.0 * half.bounds.height()).abs() < 0.1);
    assert!((full.bounds.width() - 2.0 * half.bounds.width()).abs() < 0.1);
    assert!(full.bounds.width() > full.bounds.height());

    let first = |para: usize| &layout.lines[layout.para_lines[para].0];
    assert!(layout.para_lines[0].1 > 1, "the long control must wrap");
    let continuation = &layout.lines[layout.para_lines[0].0 + 1];
    assert!((first(0).start_offset - continuation.start_offset).abs() < 0.1);
    assert!((first(1).start_offset - continuation.start_offset).abs() < 0.1);
    assert!(first(2).start_offset > continuation.start_offset, "the wide marker advances just the first line");
    for marker in [full, half, wide] {
        assert!(first(marker.para).extent.0 >= marker.bounds.x1 - 0.1, "the painted marker clears the line");
    }
    for para in [3, 4] {
        assert!((first(para).start_offset - continuation.start_offset).abs() < 0.1);
        assert!(layout.runs.iter().any(|r| r.para == para && r.chars == (0, 0) && !r.glyphs.is_empty()));
    }

    let image = render_slide(&deck, 0, &RenderOpts { scale: 1.0, ..Default::default() });
    for marker in [full, half, wide] {
        let point = placed.transform * marker.bounds.center();
        let [r, g, b, _] = image.pixel(point.x.round() as u32, point.y.round() as u32);
        assert!(r > 200 && g < 50 && b > 120, "the embedded PNG is painted for paragraph {}", marker.para);
    }
}

#[test]
fn picture_bullets_follow_text_desaturation_and_only_preview_empty_markers_during_editing() {
    let mut deck = Presentation::default();
    let media = deck.add_media("marker.png", "image/png", marker_png(18, 12, 128)).expect("marker");
    let id = ShapeId(deck.alloc_id().expect("shape id"));
    let other = ShapeId(deck.alloc_id().expect("other shape id"));
    let shape = Shape {
        id,
        xfrm: Some(Xfrm::new(100.0, 60.0, 430.0, 300.0)),
        text: Some(TextBody {
            paragraphs: ["Partly desaturated", "Fully desaturated", ""].map(|line| paragraph(line, Bullet::Picture { media }, 1.0)).into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    Arc::make_mut(&mut deck.slides[0]).shapes = vec![
        shape,
        Shape { id: other, xfrm: Some(Xfrm::new(550.0, 60.0, 80.0, 60.0)), text: Some(TextBody::from_text("Other")), ..Default::default() },
    ];
    let placed = place_slide(&deck, 0);
    let text = placed.texts.iter().find(|text| text.body.paragraphs.len() == 3).expect("picture bullets");
    let [partial, full] = text.layout.picture_bullets.as_slice() else { panic!("expected two nonempty markers") };
    let [empty] = text.layout.empty_picture_bullets.as_slice() else { panic!("expected one editor-only marker") };
    let first = |para: usize| &text.layout.lines[text.layout.para_lines[para].0];
    assert_eq!(empty.para, 2);
    assert!((first(2).start_offset - first(0).start_offset).abs() < 0.1, "the empty paragraph keeps its hanging indent");
    assert!(first(2).caret_x[0] >= empty.bounds.x1 - 0.1, "the caret starts after the marker");
    let at = |bounds: deckcraft_geom::Rect| {
        let point = text.transform * bounds.center();
        (point.x.round() as u32, point.y.round() as u32)
    };
    let (px, py) = at(partial.bounds);
    let (fx, fy) = at(full.bounds);
    let (ex, ey) = at(empty.bounds);

    let opts = || RenderOpts { transparent_background: true, ..Default::default() };
    let normal = render_slide(&deck, 0, &opts());
    let near = |actual: [u8; 4], expected: [u8; 4]| {
        assert!(actual.into_iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 3), "{actual:?} versus {expected:?}");
    };
    near(normal.pixel(px, py), [230, 16, 160, 128]);
    let state = |_: ShapeId| ShapeState {
        text_desaturation: 0.5,
        paras: vec![(0, ParaState { text_desaturation: 0.5, ..Default::default() }), (1, ParaState { text_desaturation: 1.0, ..Default::default() })],
        ..Default::default()
    };
    let animated = render_slide(&deck, 0, &RenderOpts { state: Some(&state), ..opts() });
    near(animated.pixel(px, py), [130, 76, 112, 128]);
    near(animated.pixel(fx, fy), [96, 96, 96, 128]);

    let editing_other = render_slide(&deck, 0, &RenderOpts { edit: true, editing_text: Some(other), ..opts() });
    assert_eq!(editing_other.pixel(ex, ey), [0; 4]);
    let editing_bullets = render_slide(&deck, 0, &RenderOpts { edit: true, editing_text: Some(id), ..opts() });
    near(editing_bullets.pixel(ex, ey), [230, 16, 160, 128]);
    near(editing_bullets.pixel(px, py), [230, 16, 160, 128]);
    assert_eq!(normal.pixel(ex, ey), [0; 4]);
    let exported = image::load_from_memory(&normal.to_png()).expect("rendered PNG").to_rgba8();
    assert_eq!(exported.get_pixel(ex, ey).0, [0; 4]);
}
