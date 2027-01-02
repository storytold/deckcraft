//! `place_slide` sets the text of a shape inside a group whose child coordinates scale it the way
//! the slide draws it: at the shape's size on the slide, with font sizes and insets in points.

use super::{Fill, Point, place_slide};
use deckcraft_model::style::ColorRef;
use deckcraft_model::text::TextBody;
use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, Xfrm};

/// A deck whose slide shows a shape at (100, 100), 400 × 200 points, with 24 pt black text: on its
/// own, or inside a group whose child space is `scale` times smaller than the group.
fn deck(scale: Option<f64>) -> Presentation {
    let mut body = TextBody::from_text("Placed where it is drawn");
    body.paragraphs[0].runs[0].props.size = Some(24.0);
    body.paragraphs[0].runs[0].props.fill = Some(Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::BLACK)));
    let shape = match scale {
        None => Shape { id: ShapeId(701), xfrm: Some(Xfrm::new(100.0, 100.0, 400.0, 200.0)), text: Some(body), ..Default::default() },
        Some(k) => {
            let child = Shape { id: ShapeId(701), xfrm: Some(Xfrm::new(0.0, 0.0, 400.0 / k, 200.0 / k)), text: Some(body), ..Default::default() };
            Shape {
                id: ShapeId(700),
                xfrm: Some(Xfrm::new(100.0, 100.0, 400.0, 200.0)),
                kind: ShapeKind::Group { children: vec![child], child: Xfrm::new(0.0, 0.0, 400.0 / k, 200.0 / k) },
                ..Default::default()
            }
        }
    };
    let mut p = Presentation::default();
    std::sync::Arc::make_mut(&mut p.slides[0]).shapes = vec![shape];
    p
}

/// Each placed glyph: its id, its origin on the slide and its run's drawn size (the font size
/// times the scale of the text's transform).
fn glyphs_on_slide(p: &Presentation) -> Vec<(u32, Point, f64)> {
    let placed = place_slide(p, 0);
    let mut out = vec![];
    for t in &placed.texts {
        let k = t.transform.determinant().abs().sqrt();
        for g in &t.layout.runs {
            for &(gid, x, y) in &g.glyphs {
                out.push((gid, t.transform * Point::new(x, y), g.size * k));
            }
        }
    }
    out
}

#[test]
fn text_in_a_scaled_group_is_placed_as_drawn() {
    let plain = glyphs_on_slide(&deck(None));
    assert!(!plain.is_empty());
    assert!(plain.iter().all(|g| (g.2 - 24.0).abs() < 1e-6), "{plain:?}");
    for scale in [1.0, 1600.0, 4.0, 0.25] {
        let grouped = glyphs_on_slide(&deck(Some(scale)));
        assert_eq!(grouped.len(), plain.len(), "scale {scale}");
        for (a, b) in grouped.iter().zip(&plain) {
            assert_eq!(a.0, b.0, "scale {scale}");
            assert!((a.1 - b.1).hypot() < 0.01, "scale {scale}: glyph at {:?}, on its own at {:?}", a.1, b.1);
            assert!((a.2 - b.2).abs() < 0.01, "scale {scale}: drawn at {} pt, on its own at {} pt", a.2, b.2);
        }
    }
}

/// Drawing a slide, and finding where its text is, sets only so much of it. The slide keeps it all.
#[test]
fn a_slide_with_text_without_end_shows_some_of_it() {
    use deckcraft_model::resolve::MAX_SHOWN;
    let mut p = deck(None);
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    slide.shapes[0].text = Some(TextBody::from_text(&"a b ".repeat(MAX_SHOWN / 10)));
    slide.shapes = vec![slide.shapes[0].clone(); 4];
    let shown: usize = place_slide(&p, 0).texts.iter().filter_map(|t| t.layout.lines.last()).map(|l| l.end).sum();
    assert!((MAX_SHOWN / 2..=MAX_SHOWN).contains(&shown), "{shown}");
}

/// Measuring the rows of a table doesn't take the room its text needs to be drawn.
#[test]
fn a_long_table_shows_all_its_text() {
    use deckcraft_model::resolve::MAX_SHOWN;
    use deckcraft_model::{Cell, Table, table::Row};
    let text = "a b ".repeat(MAX_SHOWN / 16);
    let cell = || Cell { text: TextBody::from_text(&text), ..Default::default() };
    let table = Table { cols: vec![300.0; 3], rows: vec![Row { height: 20.0, cells: vec![cell(), cell(), cell()] }], ..Default::default() };
    let mut p = deck(None);
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    slide.shapes[0].text = None;
    slide.shapes[0].kind = ShapeKind::Table(table);
    let shown: Vec<usize> = place_slide(&p, 0).texts.iter().filter_map(|t| t.layout.lines.last()).map(|l| l.end).collect();
    assert_eq!(shown, [text.len(); 3]);
}

/// The shadow of a group draws its text once more, which doesn't take the room of the group itself.
#[test]
fn the_shadow_of_a_group_leaves_its_text() {
    use deckcraft_model::resolve::{Ctx, MAX_SHOWN};
    let p = deck(None);
    let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap().to_show();
    let spend = |n: usize| ctx.text_room.left.set(ctx.text_room.left.get().saturating_sub(n));
    ctx.in_shadow(|| spend(MAX_SHOWN / 2));
    assert_eq!(ctx.text_room.left.get(), MAX_SHOWN);
    spend(10);
    // All the shadows of a slide share theirs.
    ctx.in_shadow(|| assert_eq!(ctx.text_room.left.get(), MAX_SHOWN / 2));
    // And measuring is paid for once, whatever is measured.
    let measured: usize = (0..9).map(|_| ctx.measuring(|| ctx.text_room.left.replace(0))).sum();
    assert_eq!((measured, ctx.text_room.left.get()), (2 * MAX_SHOWN, MAX_SHOWN - 10));
}

/// The same, drawn: what comes after a long text in a group with a shadow is still there.
#[test]
fn a_group_with_a_shadow_draws_all_its_text() {
    use deckcraft_model::resolve::MAX_SHOWN;
    use deckcraft_model::style::Shadow;
    let mut p = deck(Some(1.0));
    let slide = std::sync::Arc::make_mut(&mut p.slides[0]);
    let red = ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0));
    let shadow = Shadow {
        color: red,
        blur: 0.0,
        dist: 0.0,
        dir: 0.0,
        inner: false,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: String::new(),
        rotate_with_shape: true,
    };
    slide.shapes[0].effects = Some(deckcraft_model::Effects { outer_shadow: Some(shadow), ..Default::default() });
    let ShapeKind::Group { children, .. } = &mut slide.shapes[0].kind else { panic!("no group") };
    let mut long = children[0].clone();
    long.id = ShapeId(702);
    long.xfrm = Some(Xfrm::new(0.0, 5000.0, 4000.0, 100.0));
    long.text = Some(TextBody::from_text(&"a b ".repeat(MAX_SHOWN / 7)));
    children.insert(0, long);
    let img = crate::render_slide(&p, 0, &crate::RenderOpts::default());
    assert!(img.pixels.as_chunks::<4>().0.iter().any(|c| c[0] < 40 && c[1] < 40 && c[2] < 40), "the text is black over its red shadow");
}
