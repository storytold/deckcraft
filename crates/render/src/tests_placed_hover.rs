//! Original, programmatically authored Mouse Over targets; no external document or assets.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use deckcraft_model::text::{Action, Hyperlink, Run, RunProps};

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
    let child = Shape { id: ShapeId(701), xfrm: Some(x), hover: Some(hover()), text: Some(body()), ..Default::default() };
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
    let child = Shape { id: ShapeId(703), geom: Geom::preset("ellipse"), xfrm: Some(x), hover: Some(hover()), ..Default::default() };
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
        line: Some(Line { width: Some(6.0), ..Default::default() }),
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
