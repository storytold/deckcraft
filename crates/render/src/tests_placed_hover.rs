//! Original, programmatically authored Mouse Over targets; no external document or assets.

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
    Arc::make_mut(&mut doc.slides[0]).shapes = vec![Shape {
        id: ShapeId(700),
        xfrm: Some(deckcraft_geom::Xfrm::new(100.0, 100.0, 180.0, 300.0)),
        text: Some(body()),
        ..Default::default()
    }];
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
