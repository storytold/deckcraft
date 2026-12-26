//! Original, programmatically authored Mouse Over targets; no external document or assets.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use deckcraft_model::style::ColorRef;
use deckcraft_model::text::{Action, Hyperlink, Run, RunProps};

#[test]
fn stroke_only_hover_uses_slide_point_width_inside_scaled_groups() {
    for scale in [0.1, 10.0] {
        let child = Shape {
            id: ShapeId(710),
            xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0)),
            geom: Geom::Custom {
                paths: vec![deckcraft_model::CustomPath {
                    w: 100.0,
                    h: 100.0,
                    d: "M 0 0 L 100 100 L 100 0".into(),
                    fill: FillMode::None,
                    ..Default::default()
                }],
            },
            fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
            line: Some(Line { width: Some(6.0), fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))), ..Default::default() }),
            hover: Some(hover()),
            ..Default::default()
        };
        let group = Shape {
            id: ShapeId(711),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 100.0 * scale, 100.0 * scale)),
            kind: ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
            ..Default::default()
        };
        let mut doc = Presentation::default();
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![group];
        let placed = place_slide(&doc, 0);
        let shape = &placed.shapes[1];
        let edge = 100.0 + 100.0 * scale;
        assert!(shape.contains(Point::new(edge + 2.0, 100.0 + 50.0 * scale)));
        assert!(!shape.contains(Point::new(edge + 4.0, 100.0 + 50.0 * scale)));
        if scale > 1.0 {
            assert!(!shape.contains(Point::new(100.0 + 75.0 * scale, 100.0 + 50.0 * scale)), "an open path has no implicit filled triangle");
        }
    }
}

#[test]
fn unpainted_shapes_and_empty_group_space_do_not_receive_hover() {
    let child = Shape {
        id: ShapeId(712),
        xfrm: Some(deckcraft_geom::Xfrm::new(10.0, 10.0, 20.0, 20.0)),
        fill: Some(Fill::None),
        line: Some(Line::none()),
        ..Default::default()
    };
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(713),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 100.0, 100.0)),
        hover: Some(hover()),
        kind: ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 100.0) },
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    assert!(!placed.shapes[0].contains(Point::new(180.0, 180.0)));
    assert!(!placed.shapes[1].contains(Point::new(120.0, 120.0)));
}

#[test]
fn master_and_layout_text_cannot_borrow_a_slide_shapes_hover_identity() {
    let mut doc = Presentation::default();
    let master = Arc::make_mut(&mut doc.masters[0]);
    let source =
        Shape { id: ShapeId(714), xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 180.0, 300.0)), text: Some(body()), ..Default::default() };
    master.shapes.push(source.clone());
    master.layouts[0].shapes.push(source);
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(714),
        xfrm: Some(deckcraft_geom::Xfrm::new(500.0, 100.0, 100.0, 100.0)),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    assert!(!placed.texts.is_empty(), "master/layout text remains drawn and exportable");
    assert!(placed.hovers.is_empty(), "only slide-owned text may participate in slide target lookup");
}

#[test]
fn table_shape_hover_reaches_grown_rows_without_changing_animation_center() {
    let mut table = deckcraft_model::table::Table::new(1, 1, 100.0, 10.0);
    table.rows[0].cells[0].text = TextBody::from_text("One\nTwo\nThree\nFour");
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(715),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 100.0, 10.0)),
        kind: ShapeKind::Table(table),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    let shape = &placed.shapes[0];
    assert!(shape.contains(Point::new(150.0, 140.0)), "drawn expanded rows are targets outside the authored frame");
    let state = deckcraft_anim::AnimState { rotate: 180.0, ..Default::default() };
    let point = shape.hover_point(Point::new(150.0, 70.0), state).unwrap();
    assert!((point - Point::new(150.0, 140.0)).hypot() < 0.001, "rotation stays centered on the authored 10-point frame");
}

#[test]
fn grouped_scaled_text_hovers_use_the_drawn_point_size_layout() {
    let mut doc = Presentation::default();
    let child = Shape { id: ShapeId(716), xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 180.0, 300.0)), text: Some(body()), ..Default::default() };
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(717),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 180.0, 300.0)),
        kind: ShapeKind::Group { children: vec![child.clone()], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 180.0, 300.0) },
        ..Default::default()
    }];
    let state = |id| if id == child.id { ShapeState { scale: (2.0, 2.0), ..Default::default() } } else { ShapeState::default() };
    let placed = place_slide_with(&doc, 0, &RenderOpts { state: Some(&state), ..Default::default() });
    let mut flat = child;
    flat.xfrm = Some(deckcraft_geom::Xfrm::new(10.0, -50.0, 360.0, 600.0));
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![flat];
    let expected = place_slide(&doc, 0);
    let animation = deckcraft_anim::AnimState { scale_x: 2.0, scale_y: 2.0, ..Default::default() };
    for piece in &expected.hovers {
        let point = piece.transform * piece.rect.center();
        let authored = placed.shapes[1].hover_point(point, animation).unwrap();
        assert!(
            placed.hovers.iter().any(|h| h.span == piece.span && h.contains(authored)),
            "the scaled text wraps like the equivalent point-size box"
        );
    }
}

#[test]
fn warped_text_hover_follows_painted_words_not_the_original_line_box() {
    let mut doc = Presentation::default();
    let mut body = TextBody::from_text("ARCHED WORDART");
    body.paragraphs[0].runs[0].props.size = Some(40.0);
    body.paragraphs[0].runs[0].props.hover = Some(hover());
    body.paragraphs[0].props.align = Some(deckcraft_model::text::Align::Center);
    body.body.warp = Some("textArchUp".into());
    Arc::make_mut(&mut doc.slides[0]).shapes =
        vec![Shape { id: ShapeId(718), xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 200.0)), text: Some(body), ..Default::default() }];
    let placed = place_slide(&doc, 0);
    let image = render_slide(&doc, 0, &RenderOpts::default());
    let mut ink = 0;
    let mut hit = 0;
    let mut displaced = 0;
    let mut blank = 0;
    let mut blank_hits = 0;
    for y in (90..320).step_by(2) {
        for x in (90..520).step_by(2) {
            let at = Point::new(f64::from(x), f64::from(y));
            let contains = placed.hovers.iter().any(|h| h.contains(at));
            if image.pixel(x, y)[0] < 128 {
                ink += 1;
                hit += usize::from(contains);
                displaced += usize::from(!placed.hovers.iter().any(|h| h.transform.transform_rect_bbox(h.rect).contains(at)));
            } else {
                blank += 1;
                blank_hits += usize::from(contains);
            }
        }
    }
    assert!(displaced > 0, "the warp really moved painted text outside the original line");
    assert!(hit * 10 > ink * 9, "warped hover regions cover the visible text ({hit}/{ink})");
    assert!(blank_hits * 2 < blank, "empty box space is not a warped text target ({blank_hits}/{blank})");
}

#[test]
fn ordinary_text_is_a_shape_hover_hit_without_run_actions_or_blank_interiors() {
    let mut body = TextBody::from_text("Visible words");
    body.paragraphs[0].runs[0].props.size = Some(32.0);
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(719),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 300.0, 150.0)),
        fill: None,
        line: Some(Line::none()),
        text: Some(body),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    assert!(placed.hovers.is_empty(), "ordinary text must not acquire synthetic run actions");
    let text = &placed.texts[0];
    let line = &text.layout.lines[0];
    let (left, right) = line.spans(0, 1)[0];
    let at = text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0);
    let shape = &placed.shapes[0];
    assert!(shape.contains(at), "visible text supplies its shape's hit");
    assert!(!shape.contains(Point::new(390.0, 240.0)), "empty text-box interior stays unpainted");
    let (left, right) = line.spans(7, 8)[0];
    assert!(!shape.contains(text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0)), "spaces are not paint");
    assert!(!shape.contains_with(at, |_| ParaState { visible: false, ..Default::default() }));
    assert!(!shape.contains_with(at, |_| ParaState { opacity: 0.0, ..Default::default() }));
    let offset = kurbo::Vec2::new(0.0, 70.0);
    assert!(!shape.contains_with(at, |_| ParaState { offset, ..Default::default() }));
    assert!(shape.contains_with(at + offset, |_| ParaState { offset, ..Default::default() }));
}

#[test]
fn object_paint_supplies_hover_hits_without_an_ordinary_shape_fill() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([200, 20, 20]))).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let mut doc = Presentation::default();
    let media = doc.add_media("hover.png", "image/png", png.into_inner()).unwrap();
    let mut chart = deckcraft_model::Chart::sample(deckcraft_model::chart::ChartType::Column);
    chart.chart_fill = Some(Fill::solid(ColorRef::rgb(Rgba::rgb(200, 20, 20))));
    let kinds = [
        ShapeKind::Picture { fill: deckcraft_model::style::PictureFill { media, ..Default::default() } },
        ShapeKind::Chart(Box::new(chart)),
        ShapeKind::Media(deckcraft_model::MediaClip { video: true, ..Default::default() }),
        ShapeKind::Media(deckcraft_model::MediaClip { video: true, poster: Some(media), ..Default::default() }),
        ShapeKind::Media(deckcraft_model::MediaClip::default()),
        ShapeKind::Opaque { xml: String::new(), preview: Some(media), label: String::new(), parts: vec![] },
    ];
    for kind in kinds {
        let audio = matches!(&kind, ShapeKind::Media(clip) if !clip.video);
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
            id: ShapeId(720),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 200.0, 100.0)),
            fill: None,
            line: Some(Line::none()),
            hover: Some(hover()),
            kind,
            ..Default::default()
        }];
        let placed = place_slide(&doc, 0);
        let image = render_slide(&doc, 0, &RenderOpts::default());
        assert_ne!(image.pixel(200, 150), [255, 255, 255, 255], "the object really paints independently of shape fill");
        assert!(placed.shapes[0].contains(Point::new(200.0, 150.0)));
        assert!(!placed.shapes[0].contains(Point::new(350.0, 150.0)));
        if audio {
            assert!(!placed.shapes[0].contains(Point::new(105.0, 105.0)), "a speaker glyph does not paint its whole frame");
        }
    }
    Arc::make_mut(&mut doc.slides[0]).shapes[0].kind = ShapeKind::Opaque { xml: String::new(), preview: None, label: String::new(), parts: vec![] };
    assert!(!place_slide(&doc, 0).shapes[0].contains(Point::new(200.0, 150.0)), "an absent opaque preview paints no interior");
}

#[test]
fn transparent_picture_paint_does_not_hit_but_its_separate_background_does() {
    use deckcraft_model::style::{PictureFill, PictureMode};

    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([200, 20, 20]))).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let mut doc = Presentation::default();
    let media = doc.add_media("transparent-hover.png", "image/png", png.into_inner()).unwrap();
    for mode in [PictureMode::default(), PictureMode::Tile { sx: 1.0, sy: 1.0, tx: 0.0, ty: 0.0, flip: String::new(), align: String::new() }] {
        for background in [false, true] {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: ShapeId(721),
                xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 200.0, 100.0)),
                fill: background.then(|| Fill::solid(ColorRef::rgb(Rgba::rgb(20, 120, 200)))),
                line: Some(Line::none()),
                kind: ShapeKind::Picture { fill: PictureFill { media, alpha: Some(0.0), mode: mode.clone(), ..Default::default() } },
                hover: Some(hover()),
                ..Default::default()
            }];
            let placed = place_slide(&doc, 0);
            let image = render_slide(&doc, 0, &RenderOpts::default());
            assert_eq!(placed.shapes[0].contains(Point::new(200.0, 150.0)), background);
            assert_eq!(image.pixel(200, 150) != [255, 255, 255, 255], background, "containment follows the independently painted background");
        }
    }
}

#[test]
fn missing_picture_fallback_opacity_matches_owner_hits() {
    use deckcraft_model::style::PictureFill;

    for missing_media in [false, true] {
        let mut doc = Presentation::default();
        let media = doc.add_media("broken-hover.png", "image/png", b"not an image".to_vec()).unwrap();
        if missing_media {
            doc.media.clear();
        }
        let mut alphas = Vec::new();
        for alpha in [0.0, 0.5, 1.0] {
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: ShapeId(726),
                xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 200.0, 100.0)),
                fill: None,
                line: Some(Line::none()),
                kind: ShapeKind::Picture { fill: PictureFill { media, alpha: Some(alpha), ..Default::default() } },
                hover: Some(hover()),
                ..Default::default()
            }];
            let placed = place_slide(&doc, 0);
            let image = render_slide(&doc, 0, &RenderOpts { transparent_background: true, ..Default::default() });
            assert_eq!(placed.shapes[0].contains(Point::new(150.0, 140.0)), alpha > 0.0);
            alphas.push(image.pixel(150, 140)[3]);
            assert_eq!(image.pixel(150, 140)[3] > 0, alpha > 0.0, "the fallback and containment agree");
            assert_eq!(image.pixel(200, 150)[3] > 0, alpha > 0.0, "the fallback cross respects opacity too");
        }
        assert!(alphas[0] < alphas[1] && alphas[1] < alphas[2], "partial opacity also applies to the fallback");
    }
}

#[test]
fn transparent_picture_hover_matches_placeholder_background_precedence() {
    use deckcraft_model::style::PictureFill;
    use deckcraft_model::{Placeholder, ShapeStyle};

    let background = Fill::solid(ColorRef::rgb(Rgba::rgb(20, 120, 200)));
    let style = ShapeStyle::accent(deckcraft_color::SchemeSlot::Accent1);
    let ph = || Some(Placeholder { kind: PhType::Picture, idx: 11, ..Default::default() });
    for (layout_fill, layout_style, own_fill, own_style, painted) in [
        (None, None, None, Some(style.clone()), false),
        (None, Some(style.clone()), None, None, false),
        (Some(background.clone()), None, None, None, true),
        (Some(background.clone()), None, None, Some(style), false),
        (Some(background.clone()), None, Some(Fill::None), None, false),
        (None, None, Some(background), None, true),
    ] {
        let mut doc = Presentation::default();
        let lid = doc.slides[0].layout;
        Arc::make_mut(&mut doc.masters[0]).layouts.iter_mut().find(|l| l.id == lid).unwrap().shapes.push(Shape {
            id: ShapeId(727),
            ph: ph(),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 200.0, 100.0)),
            fill: layout_fill,
            style: layout_style,
            line: Some(Line::none()),
            ..Default::default()
        });
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
            id: ShapeId(728),
            ph: ph(),
            fill: own_fill,
            style: own_style,
            line: Some(Line::none()),
            kind: ShapeKind::Picture { fill: PictureFill { alpha: Some(0.0), ..Default::default() } },
            hover: Some(hover()),
            ..Default::default()
        }];
        let placed = place_slide(&doc, 0);
        let image = render_slide(&doc, 0, &RenderOpts::default());
        assert_eq!(placed.shapes[0].contains(Point::new(200.0, 150.0)), painted);
        assert_eq!(image.pixel(200, 150) != [255, 255, 255, 255], painted, "background precedence agrees with painting");
    }
}

#[test]
fn generated_glyph_and_picture_markers_hit_only_their_visible_paragraph() {
    use deckcraft_model::text::Bullet;

    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([200, 20, 20]))).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let mut doc = Presentation::default();
    let media = doc.add_media("marker-hover.png", "image/png", png.into_inner()).unwrap();
    for bullet in [Bullet::Char { char: "•".into() }, Bullet::Picture { media }] {
        let mut body = TextBody::from_text("First paragraph\nMarked paragraph");
        let para = &mut body.paragraphs[1];
        para.props.bullet = Some(bullet);
        para.props.margin_left = Some(60.0);
        para.props.indent = Some(-40.0);
        para.runs[0].props.size = Some(32.0);
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
            id: ShapeId(722),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 220.0)),
            fill: None,
            line: Some(Line::none()),
            text: Some(body),
            hover: Some(hover()),
            ..Default::default()
        }];
        let placed = place_slide(&doc, 0);
        let text = &placed.texts[0];
        let bounds = if let Some(marker) = text.layout.picture_bullets.first() {
            marker.bounds
        } else {
            let run = text.layout.runs.iter().find(|r| r.para == 1 && r.cells.is_empty()).unwrap();
            let &(gid, x, y) = &run.glyphs[0];
            let mut path = (*glyph(&run.face, gid)).clone();
            path.apply_affine(glyph_place(run, gid, x, y) * Affine::scale(run.size / run.face.upem));
            path.bounding_box()
        };
        let at = text.transform * bounds.center();
        let shape = &placed.shapes[0];
        assert!(shape.contains(at), "the visible marker belongs to its text owner");
        assert!(!shape.contains(text.transform * Point::new(bounds.x1 + 5.0, bounds.center().y)), "the hanging-indent gap is not painted");
        assert!(!shape.contains_with(at, |p| ParaState { visible: p != 1, ..Default::default() }));
        assert!(!shape.contains_with(at, |p| ParaState { opacity: if p == 1 { 0.0 } else { 1.0 }, ..Default::default() }));
        let offset = kurbo::Vec2::new(0.0, 90.0);
        let moved = |p| ParaState { offset: if p == 1 { offset } else { kurbo::Vec2::ZERO }, ..Default::default() };
        assert!(!shape.contains_with(at, moved), "the marker leaves its original position");
        assert!(shape.contains_with(at + offset, moved), "the marker follows the paragraph offset");
    }
}

#[test]
fn owner_text_hits_cover_both_ligature_characters_without_covering_spaces() {
    let mut body = TextBody::from_text("لا لا");
    body.paragraphs[0].runs[0].props.font = Some("DejaVu Sans".into());
    body.paragraphs[0].runs[0].props.size = Some(40.0);
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(723),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 150.0)),
        fill: None,
        line: Some(Line::none()),
        text: Some(body),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    let text = &placed.texts[0];
    assert!(!text.layout.runs.iter().flat_map(|r| &r.cells).any(|&(at, _)| at == 1), "the fixture actually shapes lam-alef as a cluster");
    let line = &text.layout.lines[0];
    for at in [0, 1, 3, 4] {
        let (left, right) = line.spans(at, at + 1)[0];
        assert!(right > left, "each ligature character owns part of the cluster");
        let point = text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0);
        assert!(placed.shapes[0].contains(point), "character {at} belongs to the text owner");
    }
    let (left, right) = line.spans(2, 3)[0];
    assert!(!placed.shapes[0].contains(text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0)));
}

#[test]
fn owner_ligature_hits_follow_the_glyph_heads_paint_across_style_changes() {
    for head_visible in [false, true] {
        for tail_visible in [false, true] {
            let props = |visible| RunProps {
                font: Some("DejaVu Sans".into()),
                size: Some(40.0),
                fill: Some(if visible { Fill::solid(ColorRef::rgb(Rgba::rgb(0, 0, 0))) } else { Fill::None }),
                ..Default::default()
            };
            let mut body = TextBody::from_text("");
            body.paragraphs[0].runs =
                vec![Run { props: props(head_visible), ..Run::new("ل") }, Run { props: props(tail_visible), ..Run::new("ا x") }];
            let mut doc = Presentation::default();
            Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
                id: ShapeId(729),
                xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 150.0)),
                fill: None,
                line: Some(Line::none()),
                text: Some(body),
                hover: Some(hover()),
                ..Default::default()
            }];
            let placed = place_slide(&doc, 0);
            let text = &placed.texts[0];
            assert!(text.layout.runs.iter().flat_map(|r| &r.cells).any(|&(at, _)| at == 0));
            assert!(!text.layout.runs.iter().flat_map(|r| &r.cells).any(|&(at, _)| at == 1), "lam-alef actually forms one cluster");
            let line = &text.layout.lines[0];
            for (at, painted) in [(0, head_visible), (1, head_visible), (2, false), (3, tail_visible)] {
                let (left, right) = line.spans(at, at + 1)[0];
                let point = text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0);
                assert_eq!(placed.shapes[0].contains(point), painted, "character {at} follows its cluster's glyph paint");
            }
            let image = render_slide(&doc, 0, &RenderOpts { transparent_background: true, ..Default::default() });
            let (left, right) = line.spans(0, 2)[0];
            let bounds = text.transform.transform_rect_bbox(Rect::new(left, line.top, right, line.bottom));
            let ink = (bounds.y0.ceil() as u32..bounds.y1.floor() as u32)
                .any(|y| (bounds.x0.ceil() as u32..bounds.x1.floor() as u32).any(|x| image.pixel(x, y)[3] > 0));
            assert_eq!(ink, head_visible, "the cluster's actual rendered ink follows the head, not the tail");
        }
    }
}

#[test]
fn owner_text_after_a_soft_break_keeps_its_logical_character_positions() {
    let mut body = TextBody::from_text("");
    body.paragraphs[0].runs = vec![Run::new("Before"), Run { kind: deckcraft_model::text::RunKind::Break, ..Run::new("") }, Run::new("After space")];
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(725),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 150.0)),
        fill: None,
        line: Some(Line::none()),
        text: Some(body),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    let text = &placed.texts[0];
    let line = &text.layout.lines[1];
    for (at, painted) in [(7, true), (12, false), (13, true)] {
        let (left, right) = line.spans(at, at + 1)[0];
        let point = text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0);
        assert_eq!(placed.shapes[0].contains(point), painted, "soft breaks must not shift the whitespace mask");
    }
}

#[test]
fn invisible_text_outlines_do_not_supply_owner_hits() {
    for (alpha, width, painted) in [(0, 2.0, false), (255, 0.0, false), (255, 2.0, true)] {
        let mut body = TextBody::from_text("Invisible");
        let props = &mut body.paragraphs[0].runs[0].props;
        props.fill = Some(Fill::None);
        props.outline = Some(Line::solid(ColorRef::rgb(Rgba::rgba(0, 0, 0, alpha)), width));
        let mut doc = Presentation::default();
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
            id: ShapeId(724),
            xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 300.0, 150.0)),
            fill: None,
            line: Some(Line::none()),
            text: Some(body),
            hover: Some(hover()),
            ..Default::default()
        }];
        let placed = place_slide(&doc, 0);
        let text = &placed.texts[0];
        let line = &text.layout.lines[0];
        let (left, right) = line.spans(0, 1)[0];
        assert_eq!(placed.shapes[0].contains(text.transform * Point::new((left + right) / 2.0, (line.top + line.bottom) / 2.0)), painted);
        let image = render_slide(&doc, 0, &RenderOpts::default());
        assert_eq!(image.pixels.chunks_exact(4).any(|pixel| pixel != [255, 255, 255, 255]), painted, "only visible outlines paint ink");
    }
}

fn hover() -> Hyperlink {
    Hyperlink { action: Action::NextSlide, tooltip: String::new(), highlight_click: false, sound: None, stop_sound: false, zoom_return: None }
}

fn body() -> TextBody {
    let props = RunProps { size: Some(24.0), hover: Some(hover()), ..Default::default() };
    let mut body = TextBody::from_text("");
    body.paragraphs[0].runs = vec![
        Run::with("One wrapped hover ", props.clone()),
        Run::with("with bold words", RunProps { bold: Some(true), ..props.clone() }),
        Run::new(" gap "),
        Run::with("separate target", props),
    ];
    body
}

#[test]
fn hover_spans_survive_formatting_and_wrapping_without_becoming_click_links() {
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes =
        vec![Shape { id: ShapeId(700), xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 180.0, 300.0)), text: Some(body()), ..Default::default() }];
    let placed = place_slide(&doc, 0);
    assert!(placed.links.is_empty(), "Mouse Over must not create PDF or show click links");
    let first = placed.hovers.first().expect("text hover geometry");
    assert!(placed.hovers.iter().filter(|h| h.span == first.span).count() > 1, "one span wraps across lines and formatting");
    let last = placed.hovers.last().unwrap();
    assert_ne!(first.span, last.span, "an unlinked gap separates identical actions");
    assert_eq!(first.link, last.link);
    assert!(placed.hovers.iter().all(|h| h.contains(h.transform * h.rect.center())), "line boxes map through the rendered text transform");
}

#[test]
fn grouped_rotated_hover_geometry_is_not_its_axis_aligned_bounding_box() {
    let mut x = deckcraft_geom::Xfrm::new(20.0, 10.0, 60.0, 20.0);
    x.rot = 35.0;
    x.flip_h = true;
    let child = Shape {
        id: ShapeId(701),
        xfrm: Some(x),
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
        hover: Some(hover()),
        text: Some(body()),
        ..Default::default()
    };
    let mut group_x = deckcraft_geom::Xfrm::new(180.0, 100.0, 300.0, 120.0);
    group_x.rot = -20.0;
    let group = Shape {
        id: ShapeId(702),
        xfrm: Some(group_x),
        kind: ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 60.0) },
        ..Default::default()
    };
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![group];
    let placed = place_slide(&doc, 0);
    let shape = placed.shapes.iter().find(|s| s.id == ShapeId(701)).unwrap();
    assert!(shape.contains(shape.rect.center()));
    let corner = Point::new(shape.rect.x0 + 0.01, shape.rect.y0 + 0.01);
    assert!(!shape.contains(corner), "the rotated box's empty bounding-box corner is not an entry");
    let text = placed.hovers.first().expect("hover-only text uses the existing layout");
    assert!(text.contains(text.transform * text.rect.center()));
    let bbox = text.transform.transform_rect_bbox(text.rect);
    assert!(!text.contains(Point::new(bbox.x0 + 0.001, bbox.y0 + 0.001)), "text targets retain their orientation too");
}

#[test]
fn hover_animation_uses_shape_local_axes_inside_a_transformed_group_and_respects_reveal_clips() {
    let mut x = deckcraft_geom::Xfrm::new(10.0, 10.0, 40.0, 20.0);
    x.rot = 35.0;
    let child = Shape {
        id: ShapeId(703),
        geom: Geom::preset("ellipse"),
        xfrm: Some(x),
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
        hover: Some(hover()),
        ..Default::default()
    };
    let mut gx = deckcraft_geom::Xfrm::new(100.0, 80.0, 300.0, 180.0);
    gx.rot = 20.0;
    let child_space = deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 60.0);
    let parent = deckcraft_geom::group_child_affine(&gx, Rect::new(0.0, 0.0, 100.0, 60.0));
    let group =
        Shape { id: ShapeId(704), xfrm: Some(gx), kind: ShapeKind::Group { children: vec![child], child: child_space }, ..Default::default() };
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![group];
    let placed = place_slide(&doc, 0);
    let shape = &placed.shapes[1];
    let state = deckcraft_anim::AnimState { offset_x: 12.0, scale_x: 1.8, scale_y: 0.7, rotate: 30.0, ..Default::default() };
    let around = Affine::translate((20.0, 10.0))
        * Affine::rotate(30.0_f64.to_radians())
        * Affine::scale_non_uniform(1.8, 0.7)
        * Affine::translate((-20.0, -10.0));
    let animated = parent * Affine::translate((12.0, 0.0)) * x.affine() * around;
    let original = parent * x.affine();
    let inside = Point::new(25.0, 10.0);
    let unanimated = shape.hover_point(animated * inside, state).unwrap();
    assert!((unanimated - original * inside).hypot() < 0.001, "animation axes are local to the already rotated child");
    assert!(shape.contains(unanimated));
    assert!(!shape.contains(original * Point::new(0.01, 0.01)), "the ellipse does not occupy its box's corners");
    let clipped = deckcraft_anim::AnimState { clip: Some([0.0, 0.0, 0.5, 1.0]), ..state };
    assert!(shape.hover_point(animated * inside, clipped).is_none(), "unrevealed target area cannot receive Mouse Over");
}

#[test]
fn stroked_open_shape_hover_hits_the_drawn_path_not_the_whole_bounding_box() {
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(705),
        geom: Geom::preset("line"),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 100.0, 100.0)),
        line: Some(Line { width: Some(6.0), fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))), ..Default::default() }),
        hover: Some(hover()),
        ..Default::default()
    }];
    let placed = place_slide(&doc, 0);
    let shape = &placed.shapes[0];
    assert!(shape.contains(Point::new(150.0, 151.0)), "a point within the line's stroke receives the hover");
    assert!(!shape.contains(Point::new(150.0, 185.0)), "the open path does not fill its box");
}

#[test]
fn camera_turned_text_hover_covers_the_rendered_words_without_moving_click_links() {
    for grouped in [false, true] {
        let mut body = TextBody::from_text("Camera hover words");
        let props = &mut body.paragraphs[0].runs[0].props;
        props.size = Some(24.0);
        props.fill = Some(Fill::solid(deckcraft_model::style::ColorRef::rgb(Rgba::BLACK)));
        props.hover = Some(hover());
        props.link = Some(hover());
        let text = Shape {
            id: ShapeId(706),
            xfrm: Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 180.0, 80.0)),
            text: Some(body),
            fill: Some(Fill::None),
            line: Some(Line::none()),
            effects: Some(Effects {
                raw3d: Some(r#"<a:scene3d><a:camera prst="isometricOffAxis1Right"/><a:lightRig rig="threePt" dir="t"/></a:scene3d>"#.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut baseline = text.clone();
        baseline.effects = None;
        let wrap = |text| Shape {
            id: ShapeId(707),
            xfrm: Some(deckcraft_geom::Xfrm::new(200.0, 180.0, 360.0, 120.0)),
            kind: ShapeKind::Group { children: vec![text], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 180.0, 80.0) },
            ..Default::default()
        };
        let mut doc = Presentation::default();
        if !grouped {
            baseline.xfrm.as_mut().unwrap().x = 200.0;
            baseline.xfrm.as_mut().unwrap().y = 180.0;
        }
        let mut turned = text;
        if !grouped {
            turned.xfrm = baseline.xfrm;
        }
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![if grouped { wrap(turned) } else { turned }];
        let placed = place_slide(&doc, 0);
        let image = render_slide(&doc, 0, &RenderOpts::default());
        let mut ink = 0;
        let mut hit = 0;
        for y in 0..image.height {
            for x in 0..image.width {
                let pixel = image.pixel(x, y);
                if pixel[0].max(pixel[1]).max(pixel[2]) < 100 {
                    ink += 1;
                    hit += usize::from(placed.hovers.iter().any(|h| h.contains(Point::new(x as f64 + 0.5, y as f64 + 0.5))));
                }
            }
        }
        assert!(ink > 0);
        assert!(hit * 10 > ink * 9, "hover geometry covers the actual camera-turned glyphs, grouped={grouped}: {hit}/{ink}");
        Arc::make_mut(&mut doc.slides[0]).shapes = vec![if grouped { wrap(baseline) } else { baseline }];
        let unturned = place_slide(&doc, 0);
        assert_eq!(placed.links[0].rect, unturned.links[0].rect, "this hover fix must leave click-link placement unchanged");
    }
}

#[test]
fn grouped_rounded_hover_outline_matches_the_equivalent_rendered_flat_shape() {
    let flat = Shape {
        id: ShapeId(708),
        geom: Geom::preset("roundRect"),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 400.0, 50.0)),
        hover: Some(hover()),
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
        line: Some(Line::none()),
        ..Default::default()
    };
    let mut child = flat.clone();
    child.xfrm = Some(deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 50.0));
    let group = Shape {
        id: ShapeId(709),
        xfrm: flat.xfrm,
        kind: ShapeKind::Group { children: vec![child], child: deckcraft_geom::Xfrm::new(0.0, 0.0, 100.0, 50.0) },
        ..Default::default()
    };
    let mut doc = Presentation::default();
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![flat.clone()];
    let plain = place_slide(&doc, 0);
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![group];
    let grouped = place_slide(&doc, 0);
    let outline = shape_geometry(&flat, 400.0, 50.0);
    for y in (102..148).step_by(2) {
        for x in (102..498).step_by(2) {
            let local = Point::new((x - 100) as f64, (y - 100) as f64);
            if outline.paths.iter().any(|p| deckcraft_geom::dist_to_path(&p.path, local) < 2.0) {
                continue;
            }
            let point = Point::new(x as f64, y as f64);
            assert_eq!(
                grouped.shapes[1].contains(point),
                plain.shapes[0].contains(point),
                "group scaling must not stretch a preset's corner radius at {point:?}"
            );
        }
    }
}
