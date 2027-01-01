use super::{
    ColorRef, Fill, LayoutType, MediaClip, Paragraph, PhType, Placeholder, Presentation, Run, RunProps, SchemeSlot, Shape, ShapeId, ShapeKind,
    ShapeStyle, Slide, Table, TextBody, Theme, Xfrm, defaults, ink_pressure_is_legacy, ink_sample_width, parent_of, resolve, sibling_list_mut, style,
    text, theme, walk,
};
use crate::resolve::Ctx;

#[test]
fn new_presentation_is_valid() {
    let p = Presentation::default();
    assert_eq!(p.slides.len(), 1);
    assert_eq!(p.masters.len(), 1);
    assert_eq!(p.masters[0].layouts.len(), 11);
    assert!(p.validate().is_empty(), "{:?}", p.validate());
    let s = &p.slides[0];
    let (m, l) = p.master_for(s).unwrap();
    assert_eq!(l.unwrap().kind, LayoutType::Title);
    assert_eq!(m.theme.name, "DeckCraft");
    // Title slide has a centred title and a subtitle.
    let kinds: Vec<_> = s.shapes.iter().filter_map(|x| x.ph_type()).collect();
    assert_eq!(kinds, vec![PhType::CtrTitle, PhType::SubTitle]);
}

#[test]
fn placeholder_inherits_position_and_styles() {
    let p = Presentation::default();
    let s = &p.slides[0];
    let ctx = Ctx::for_slide(&p, s).unwrap();
    let title = &s.shapes[0];
    let x = resolve::xfrm(&ctx, title);
    assert!((x.x - 120.0).abs() < 1e-9 && (x.w - 720.0).abs() < 1e-9);
    let lvl = resolve::level_style(&ctx, title, 0);
    assert_eq!(lvl.run.size, Some(60.0)); // layout overrides the master's 44
    assert_eq!(lvl.para.align, Some(text::Align::Center));
    assert_eq!(resolve::font_family(&ctx, &lvl.run), "Inter");
    let body = resolve::body(&ctx, title);
    assert_eq!(body.anchor, Some(text::Anchor::Bottom));
}

#[test]
fn body_levels_from_master() {
    let mut p = Presentation::default();
    let lay = defaults::layout_of_kind(&p, LayoutType::TitleAndContent).unwrap();
    let s = defaults::new_slide(&mut p, lay).expect("slide");
    let ctx = Ctx::for_slide(&p, &s).unwrap();
    let body = &s.shapes[1];
    assert_eq!(body.ph_type(), Some(PhType::Obj));
    let l0 = resolve::level_style(&ctx, body, 0);
    let l1 = resolve::level_style(&ctx, body, 1);
    assert_eq!(l0.run.size, Some(28.0));
    assert_eq!(l1.run.size, Some(24.0));
    assert!(matches!(l0.para.bullet, Some(text::Bullet::Char { .. })));
}

#[test]
fn shape_style_fill_resolves_through_theme() {
    let p = Presentation::default();
    let s = &p.slides[0];
    let ctx = Ctx::for_slide(&p, s).unwrap();
    let sh = Shape { style: Some(ShapeStyle::accent(SchemeSlot::Accent1)), xfrm: Some(Xfrm::new(0.0, 0.0, 10.0, 10.0)), ..Default::default() };
    let (f, ph) = resolve::fill(&ctx, &sh);
    let Some(Fill::Solid { color }) = f else { panic!("expected solid") };
    assert_eq!(ctx.color(&color, ph), p.masters[0].theme.colors.get(SchemeSlot::Accent1));
    let (l, ph) = resolve::line(&ctx, &sh);
    assert!(l.width.is_some());
    assert!(ph.is_some());
}

#[test]
fn a_gradient_without_stops_takes_them_from_its_style() {
    // `a:gradFill` with only a direction: PowerPoint fills it with the stops of the theme gradient
    // the style's fillRef names, in the style's colour, along the shape's own direction.
    let p = Presentation::default();
    let s = &p.slides[0];
    let ctx = Ctx::for_slide(&p, s).unwrap();
    let own = style::Gradient {
        tile: [0.0; 4],
        stops: vec![],
        shape: style::GradientShape::Linear { angle: 45.0, scaled: true },
        rotate_with_shape: true,
        flip: None,
    };
    let mut st = ShapeStyle::accent(SchemeSlot::Accent2);
    st.fill_ref.0 = 3;
    let sh = Shape { style: Some(st.clone()), fill: Some(Fill::Gradient(own.clone())), ..Default::default() };
    let (f, ph) = resolve::fill(&ctx, &sh);
    let Some(Fill::Gradient(g)) = f else { panic!("expected a gradient") };
    let Some(Fill::Gradient(theme)) = p.masters[0].theme.format.fills.get(2).cloned() else { panic!("theme fill 3 is a gradient") };
    assert_eq!(g.stops, theme.stops);
    assert_eq!(g.shape, own.shape, "the shape's own direction");
    assert_eq!(ph, Some(p.masters[0].theme.colors.get(SchemeSlot::Accent2)));
    // A solid style fill has no stops to give: the gradient stays empty (draws nothing).
    st.fill_ref.0 = 1;
    let sh = Shape { style: Some(st), fill: Some(Fill::Gradient(own.clone())), ..Default::default() };
    assert_eq!(resolve::fill(&ctx, &sh).0, Some(Fill::Gradient(own)));
}

#[test]
fn serde_roundtrip() {
    let p = Presentation::default();
    let j = serde_json::to_string(&p).unwrap();
    let q: Presentation = serde_json::from_str(&j).unwrap();
    assert_eq!(p, q);
    // Unknown and missing fields are tolerated.
    let q: Presentation = serde_json::from_str(r#"{"slides":[],"zzz":1}"#).unwrap();
    assert!(q.slides.is_empty());
}

/// A deck whose ids are used up (a hostile file can arrive that way) yields no further ids:
/// allocating never repeats one (#407).
#[test]
fn exhausted_id_space_allocates_nothing() {
    let mut p = Presentation { next_id: u32::MAX, ..Default::default() };
    assert_eq!(p.alloc_id(), None);
    assert_eq!(p.alloc_id(), None);
    assert!(p.add_media("x.png", "image/png", vec![9]).is_none(), "fresh media bytes are refused too");
    let lay = defaults::layout_of_kind(&p, LayoutType::TitleAndContent).unwrap_or_default();
    assert!(defaults::new_slide(&mut p, lay).is_none(), "a new slide is refused");
}

#[test]
fn ids_are_unique_and_fix_next_id() {
    let mut p = Presentation::default();
    let a = p.alloc_id().expect("ids");
    let b = p.alloc_id().expect("ids");
    assert!(b > a);
    p.next_id = 0;
    p.fix_next_id();
    assert!(p.next_id >= b.min(p.next_id));
    let c = p.alloc_id().expect("ids");
    let mut all = vec![];
    for s in &p.slides {
        all.push(s.id.0);
        walk(&s.shapes, &mut |sh, _| all.push(sh.id.0));
    }
    assert!(!all.contains(&c));
}

#[test]
fn group_find_and_walk() {
    let child = Shape { id: ShapeId(900), ..Default::default() };
    let g = Shape { id: ShapeId(901), kind: ShapeKind::Group { children: vec![child], child: Xfrm::new(0.0, 0.0, 1.0, 1.0) }, ..Default::default() };
    let mut slide = Slide { shapes: vec![g], ..Default::default() };
    assert!(slide.shape(ShapeId(900)).is_some());
    assert!(slide.shape_mut(ShapeId(900)).is_some());
    let mut n = 0;
    walk(&slide.shapes, &mut |_, _| n += 1);
    assert_eq!(n, 2);
}

#[test]
fn text_body_helpers() {
    let mut t = TextBody::from_text("Hello\nWorld");
    assert_eq!(t.text(), "Hello\nWorld");
    assert_eq!(t.char_len(), 11);
    t.paragraphs[0].runs.push(Run::new(" there"));
    t.paragraphs[0].normalize();
    assert_eq!(t.paragraphs[0].runs.len(), 1);
    assert_eq!(t.paragraphs[0].text(), "Hello there");
}

#[test]
fn builtin_themes_have_distinct_names() {
    let t = theme::builtin_themes();
    let mut names: Vec<_> = t.iter().map(|t| t.name.clone()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), t.len());
    assert!(t.len() >= 8);
}

#[test]
fn four_by_three_master_scales() {
    let p = defaults::blank_presentation(defaults::STANDARD, Theme::default(), true);
    let m = &p.masters[0];
    let title = m.shapes.iter().find(|s| s.ph_type() == Some(PhType::Title)).unwrap();
    let x = title.xfrm.unwrap();
    assert!(x.x + x.w <= 720.0 + 1e-6);
}

#[test]
fn hyperlinked_runs_take_the_theme_hyperlink_look() {
    use crate::text::{Action, Hyperlink, Paragraph, RunProps};
    let p = Presentation::default();
    let s = &p.slides[0];
    let ctx = Ctx::for_slide(&p, s).unwrap();
    let title = &s.shapes[0];
    let para = Paragraph::default();
    let link = Some(Hyperlink {
        action: Action::Url { url: "https://example.org".into() },
        tooltip: String::new(),
        highlight_click: false,
        sound: None,
        stop_sound: false,
        zoom_return: None,
    });
    let hlink = Some(Fill::solid(ColorRef::scheme(SchemeSlot::Hlink)));
    // The title's master style colours its text tx1; a link is hlink and underlined instead.
    assert_eq!(resolve::run(&ctx, title, &para, &RunProps::default()).fill, Some(Fill::solid(ColorRef::scheme(SchemeSlot::Tx1))));
    let r = resolve::run(&ctx, title, &para, &RunProps { link: link.clone(), ..Default::default() });
    assert_eq!((r.fill, r.underline.as_deref()), (hlink.clone(), Some("sng")));
    assert_eq!(ctx.color(&ColorRef::scheme(SchemeSlot::Hlink), None), p.masters[0].theme.colors.get(SchemeSlot::Hlink));
    // A slide link looks the same.
    let slide = Some(Hyperlink {
        action: Action::Slide { slide: s.id },
        tooltip: String::new(),
        highlight_click: false,
        sound: None,
        stop_sound: false,
        zoom_return: None,
    });
    assert_eq!(resolve::run(&ctx, title, &para, &RunProps { link: slide, ..Default::default() }).fill, hlink);
    // The run's own colour and underline win; u="none" removes the underline.
    let red = Some(Fill::solid(ColorRef::rgb(deckcraft_color::Rgba::rgb(255, 0, 0))));
    let own = RunProps { link: link.clone(), fill: red.clone(), underline: Some("none".into()), ..Default::default() };
    let r = resolve::run(&ctx, title, &para, &own);
    assert_eq!((r.fill, r.underline.as_deref()), (red, Some("none")));
    let dbl = resolve::run(&ctx, title, &para, &RunProps { link, underline: Some("dbl".into()), ..Default::default() });
    assert_eq!((dbl.fill, dbl.underline.as_deref()), (hlink, Some("dbl")));
}

#[test]
fn linked_text_stays_readable_on_accent_filled_shapes_in_builtin_themes() {
    use crate::text::{Action, Hyperlink};

    for built_in in theme::builtin_themes() {
        let mut p = Presentation::default();
        std::sync::Arc::make_mut(&mut p.masters[0]).theme = built_in.clone();
        let s = &p.slides[0];
        let ctx = Ctx::for_slide(&p, s).unwrap();
        let link = RunProps {
            link: Some(Hyperlink {
                action: Action::Url { url: "https://example.org".into() },
                tooltip: String::new(),
                highlight_click: false,
                sound: None,
                stop_sound: false,
                zoom_return: None,
            }),
            ..Default::default()
        };
        for slot in [SchemeSlot::Accent1, SchemeSlot::Accent2, SchemeSlot::Accent3, SchemeSlot::Accent4, SchemeSlot::Accent5, SchemeSlot::Accent6] {
            let shape = Shape { style: Some(ShapeStyle::accent(slot)), ..Default::default() };
            let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
            let background = ctx.color(&ColorRef::scheme(slot), None);
            let contrast = resolve::text_color(&ctx, &resolved).contrast(background);
            assert!(contrast >= 4.5, "{} {slot:?}: link contrast {contrast:.1}:1", built_in.name);
        }
    }
}

#[test]
fn other_themes_keep_their_hyperlink_colour_on_any_fill() {
    use crate::text::{Action, Hyperlink};
    use deckcraft_color::Rgba;

    // An opened deck's own theme, here under a built-in name, with a link the colour of Accent 1.
    let mut p = Presentation::default();
    let colors = &mut std::sync::Arc::make_mut(&mut p.masters[0]).theme.colors;
    colors.set(SchemeSlot::Accent1, Rgba::rgb(21, 96, 130));
    colors.set(SchemeSlot::Hlink, Rgba::rgb(21, 96, 130));
    let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
    let shape = Shape { style: Some(ShapeStyle::accent(SchemeSlot::Accent1)), ..Default::default() };
    let link = RunProps {
        link: Some(Hyperlink {
            action: Action::Url { url: "https://example.org".into() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }),
        ..Default::default()
    };
    let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
    assert_eq!(resolved.fill, Some(Fill::solid(ColorRef::scheme(SchemeSlot::Hlink))));
}

#[test]
fn a_hyperlink_colour_the_user_picked_is_kept_with_built_in_accents() {
    use crate::text::{Action, Hyperlink};

    // The built-in accents with a hyperlink colour set in Create New Theme Colors, almost the colour of Accent 1.
    let mut p = Presentation::default();
    let colors = &mut std::sync::Arc::make_mut(&mut p.masters[0]).theme.colors;
    let accent = colors.get(SchemeSlot::Accent1);
    colors.set(SchemeSlot::Hlink, deckcraft_color::Rgba::rgb(accent.r ^ 1, accent.g, accent.b));
    let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
    let shape = Shape { style: Some(ShapeStyle::accent(SchemeSlot::Accent1)), ..Default::default() };
    let link = RunProps {
        link: Some(Hyperlink {
            action: Action::Url { url: "https://example.org".into() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }),
        ..Default::default()
    };
    let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
    assert_eq!(resolved.fill, Some(Fill::solid(ColorRef::scheme(SchemeSlot::Hlink))));
}

#[test]
fn linked_text_uses_opaque_highlight_as_its_background() {
    use crate::text::{Action, Hyperlink};
    use deckcraft_color::Rgba;

    let p = Presentation::default();
    let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
    let shape = Shape { fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))), ..Default::default() };
    let link = RunProps {
        highlight: Some(ColorRef::rgb(Rgba::WHITE)),
        link: Some(Hyperlink {
            action: Action::Url { url: "https://example.org".into() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }),
        ..Default::default()
    };
    let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
    assert!(resolve::text_color(&ctx, &resolved).contrast(Rgba::WHITE) >= 4.5);
}

#[test]
fn translucent_highlight_keeps_the_theme_hyperlink_colour() {
    use crate::text::{Action, Hyperlink};
    use deckcraft_color::Rgba;

    let p = Presentation::default();
    let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
    let shape = Shape { style: Some(ShapeStyle::accent(SchemeSlot::Accent1)), ..Default::default() };
    let link = RunProps {
        highlight: Some(ColorRef::rgb(Rgba::WHITE.with_alpha(128))),
        link: Some(Hyperlink {
            action: Action::Url { url: "https://example.org".into() },
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        }),
        ..Default::default()
    };
    let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
    assert_eq!(resolved.fill, Some(Fill::solid(ColorRef::scheme(SchemeSlot::Hlink))));
}

#[test]
fn automatic_hyperlink_ink_rejects_transparent_theme_colours() {
    use crate::text::{Action, Hyperlink};
    use deckcraft_color::Rgba;

    for alpha in [0, 128] {
        for transparent_hlink in [false, true] {
            let mut p = Presentation::default();
            let colors = &mut std::sync::Arc::make_mut(&mut p.masters[0]).theme.colors;
            // A built-in hyperlink colour is replaced when it is unreadable on the highlight, so the
            // highlight is that colour. A transparent one is replaced on any opaque background.
            let background = if transparent_hlink {
                colors.set(SchemeSlot::Hlink, Rgba::BLACK.with_alpha(alpha));
                Rgba::WHITE
            } else {
                colors.get(SchemeSlot::Hlink)
            };
            colors.set(SchemeSlot::Dk1, Rgba::BLACK.with_alpha(alpha));
            colors.set(SchemeSlot::Lt1, Rgba::WHITE);
            let ctx = Ctx::for_slide(&p, &p.slides[0]).unwrap();
            let shape = Shape::default();
            let mut link = RunProps {
                highlight: Some(ColorRef::rgb(background)),
                link: Some(Hyperlink {
                    action: Action::Url { url: "https://example.org".into() },
                    tooltip: String::new(),
                    highlight_click: false,
                    sound: None,
                    stop_sound: false,
                    zoom_return: None,
                }),
                ..Default::default()
            };
            let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
            let ink = resolve::text_color(&ctx, &resolved);
            assert_eq!(ink.a, 255, "automatic link ink must be opaque");
            assert!(ink.contrast(background) >= 4.5);

            // Explicit run ink is an author decision, even when it is translucent.
            link.fill = Some(Fill::solid(ColorRef::rgb(Rgba::BLACK.with_alpha(alpha))));
            let resolved = resolve::run(&ctx, &shape, &Paragraph::default(), &link);
            assert_eq!(resolved.fill, link.fill);
        }
    }
}

#[test]
fn a_layout_colour_map_override_applies_to_its_slides() {
    // A dark "section" layout maps bg1→dk1 and tx1→lt1; a slide on it that keeps the master
    // mapping (`masterClrMapping`) follows the layout, as PowerPoint draws it.
    let mut p = Presentation::default();
    let dark: Vec<(String, String)> =
        [("bg1", "dk1"), ("tx1", "lt1"), ("bg2", "dk2"), ("tx2", "lt2")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let layout = p.slides[0].layout;
    let m = std::sync::Arc::make_mut(&mut p.masters[0]);
    let colors = m.theme.colors.clone();
    m.layouts.iter_mut().find(|l| l.id == layout).unwrap().color_map = Some(dark.clone());
    let s: Slide = (*p.slides[0]).clone();
    let ctx = Ctx::for_slide(&p, &s).unwrap();
    assert_eq!(ctx.color(&ColorRef::scheme(SchemeSlot::Bg1), None), colors.get(SchemeSlot::Dk1));
    assert_eq!(ctx.color(&ColorRef::scheme(SchemeSlot::Tx2), None), colors.get(SchemeSlot::Lt2));
    assert_eq!(ctx.scheme.get(SchemeSlot::Lt1), colors.get(SchemeSlot::Dk1));
    // The slide's own override wins over the layout's.
    let mut own = s.clone();
    own.color_map = Some([("bg1", "lt1"), ("tx1", "dk1")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
    let ctx = Ctx::for_slide(&p, &own).unwrap();
    assert_eq!(ctx.color(&ColorRef::scheme(SchemeSlot::Bg1), None), colors.get(SchemeSlot::Lt1));
    // The layout itself draws with its override; the master keeps its own map.
    let m = &p.masters[0];
    let l = m.layout(layout).unwrap();
    assert_eq!(Ctx::for_layout(&p, m, l).color(&ColorRef::scheme(SchemeSlot::Bg1), None), colors.get(SchemeSlot::Dk1));
    assert_eq!(Ctx::for_master(&p, m).color(&ColorRef::scheme(SchemeSlot::Bg1), None), colors.get(SchemeSlot::Lt1));
}

#[test]
fn a_placeholder_takes_a_layout_placeholder_by_idx_alone() {
    // As PowerPoint draws a probe deck whose layout has a title (idx 0, orange), a body (idx 1,
    // green) and a picture slot (idx 15, white). A slide placeholder takes the layout placeholder of
    // its idx whatever the types say; one with another idx takes none, and the orphan idx
    // 4294967295 (a placeholder pasted from another deck) takes none and goes to the master.
    let mut p = Presentation::default();
    let layout = p.slides[0].layout;
    let m = std::sync::Arc::make_mut(&mut p.masters[0]);
    let l = m.layouts.iter_mut().find(|l| l.id == layout).unwrap();
    let slot = |id: u32, kind: PhType, idx: u32, color: SchemeSlot| Shape {
        id: ShapeId(id),
        ph: Some(Placeholder { kind, idx, ..Default::default() }),
        xfrm: Some(Xfrm::new(10.0 * f64::from(id), 10.0, 100.0, 100.0)),
        fill: Some(Fill::Solid { color: ColorRef::scheme(color) }),
        ..Default::default()
    };
    l.shapes = vec![
        slot(1, PhType::Title, 0, SchemeSlot::Accent1),
        slot(2, PhType::Body, 1, SchemeSlot::Accent2),
        slot(3, PhType::Picture, 15, SchemeSlot::Bg1),
    ];
    let slide: Slide = (*p.slides[0]).clone();
    let ctx = Ctx::for_slide(&p, &slide).unwrap();
    let probe = |kind: PhType, idx: u32| Shape { id: ShapeId(9), ph: Some(Placeholder { kind, idx, ..Default::default() }), ..Default::default() };
    let paired = |kind: PhType, idx: u32| resolve::parents(&ctx, &probe(kind, idx)).0.map(|s| s.id.0);
    // The same idx pairs, whatever the types (D1, D2, E1, E2 and the controls of the probe decks).
    assert_eq!(paired(PhType::Obj, 15), Some(3));
    assert_eq!(paired(PhType::Body, 15), Some(3));
    assert_eq!(paired(PhType::Obj, 1), Some(2));
    assert_eq!(paired(PhType::Title, 1), Some(2));
    assert_eq!(paired(PhType::Title, 0), Some(1));
    assert_eq!(paired(PhType::Body, 0), Some(1));
    assert_eq!(paired(PhType::Obj, 0), Some(1));
    // Another idx or the orphan one pairs with nothing, with the same type or not (A1-A5, B3, B4, D4, D5).
    for (kind, idx) in
        [(PhType::Obj, u32::MAX), (PhType::Body, u32::MAX), (PhType::Title, u32::MAX), (PhType::Obj, 7), (PhType::Body, 7), (PhType::Title, 7)]
    {
        let sh = probe(kind, idx);
        assert_eq!(paired(kind, idx), None, "{kind:?} idx {idx}");
        assert!(resolve::fill(&ctx, &sh).0.is_none(), "{kind:?} idx {idx} takes a layout fill");
    }
    assert!(matches!(resolve::fill(&ctx, &probe(PhType::Obj, 15)).0, Some(Fill::Solid { .. })));
    // The text style group follows the layout placeholder: a body paired with the title is drawn in
    // the title style, a title paired with the body in the body style (D1, E1).
    let m = &p.masters[0];
    assert!(std::ptr::eq(resolve::master_list_style(&ctx, &probe(PhType::Body, 0)), &m.title_style));
    assert!(std::ptr::eq(resolve::master_list_style(&ctx, &probe(PhType::Title, 1)), &m.body_style));
    assert!(std::ptr::eq(resolve::master_list_style(&ctx, &probe(PhType::Title, 7)), &m.title_style));
    // Without a placeholder of idx 0 in the layout, idx 0 is an idx like any other: nothing pairs by
    // type, so a body, a title, a subtitle and a bare placeholder are all unpaired (G1-G9), and
    // their text still draws in the master's style for their type.
    let mut q = p.clone();
    std::sync::Arc::make_mut(&mut q.masters[0]).layouts.iter_mut().find(|l| l.id == layout).unwrap().shapes.retain(|s| s.id != ShapeId(1));
    let slide: Slide = (*q.slides[0]).clone();
    let ctx = Ctx::for_slide(&q, &slide).unwrap();
    for kind in [PhType::Body, PhType::Obj, PhType::Title, PhType::CtrTitle, PhType::SubTitle] {
        let sh = probe(kind, 0);
        assert!(resolve::parents(&ctx, &sh).0.is_none(), "{kind:?} idx 0 pairs by type");
        assert!(resolve::lacks_frame(&ctx, &sh), "{kind:?} idx 0 has no frame");
    }
    let m = &q.masters[0];
    assert!(std::ptr::eq(resolve::master_list_style(&ctx, &probe(PhType::Body, 0)), &m.body_style));
    assert!(std::ptr::eq(resolve::master_list_style(&ctx, &probe(PhType::Title, 0)), &m.title_style));
}

#[test]
fn an_unpaired_placeholder_has_no_frame_but_the_orphan_takes_the_masters() {
    // Probe deck slides C1-C3, D4, D5, G1-G9: with an idx no layout placeholder has (0 included), a placeholder takes no
    // frame from the master and, with none of its own, is not drawn; the orphan idx takes the
    // master's frame, as a placeholder of its type does.
    let p = Presentation::default();
    let slide: Slide = (*p.slides[0]).clone();
    let ctx = Ctx::for_slide(&p, &slide).unwrap();
    let probe = |kind: PhType, idx: u32, frame: bool| Shape {
        id: ShapeId(9),
        ph: Some(Placeholder { kind, idx, ..Default::default() }),
        xfrm: frame.then(|| Xfrm::new(1.0, 2.0, 30.0, 40.0)),
        ..Default::default()
    };
    for kind in [PhType::Obj, PhType::Body, PhType::Title] {
        assert!(resolve::unpaired_placeholder(&ctx, &probe(kind, 7, false)), "{kind:?} idx 7");
        assert!(resolve::lacks_frame(&ctx, &probe(kind, 7, false)), "{kind:?} idx 7 has no frame");
        assert!(!resolve::lacks_frame(&ctx, &probe(kind, 7, true)), "{kind:?} idx 7 with a frame of its own");
        assert!(!resolve::unpaired_placeholder(&ctx, &probe(kind, u32::MAX, false)));
        assert!(!resolve::lacks_frame(&ctx, &probe(kind, u32::MAX, false)));
    }
    // A shape that is no placeholder, and one on a layout or master, always has a frame.
    assert!(!resolve::lacks_frame(&ctx, &Shape::default()));
    let orphan = probe(PhType::Obj, u32::MAX, false);
    let master_body = p.masters[0].shapes.iter().find(|s| s.ph_type() == Some(PhType::Body)).and_then(|s| s.xfrm).unwrap();
    assert_eq!(resolve::xfrm(&ctx, &orphan), master_body);
    assert_ne!(resolve::xfrm(&ctx, &probe(PhType::Obj, 7, false)), master_body);
    // Nor do the master placeholder's body properties reach an unpaired one: its title text sits at
    // the top of its frame (probe deck slide G6), while the orphan's takes the master title's anchor.
    let anchor = |idx: u32| resolve::body(&ctx, &probe(PhType::Title, idx, true)).anchor;
    assert_eq!(anchor(7), Some(text::Anchor::Top));
    assert_ne!(anchor(u32::MAX), anchor(7), "the master's title is anchored differently");
}

#[test]
fn sibling_lists_and_parents_reach_into_groups() {
    let leaf = |id: u32| Shape { id: ShapeId(id), ..Default::default() };
    let group = |id: u32, children: Vec<Shape>| Shape {
        id: ShapeId(id),
        kind: ShapeKind::Group { children, child: Default::default() },
        ..Default::default()
    };
    let mut tree = vec![leaf(1), group(2, vec![leaf(3), group(4, vec![leaf(5)])]), leaf(6)];
    assert_eq!(parent_of(&tree, ShapeId(1)), Some(None));
    assert_eq!(parent_of(&tree, ShapeId(3)), Some(Some(ShapeId(2))));
    assert_eq!(parent_of(&tree, ShapeId(5)), Some(Some(ShapeId(4))));
    assert_eq!(parent_of(&tree, ShapeId(9)), None);
    let ids = |v: &Vec<Shape>| v.iter().map(|s| s.id.0).collect::<Vec<_>>();
    assert_eq!(sibling_list_mut(&mut tree, ShapeId(6)).map(|v| ids(v)), Some(vec![1, 2, 6]));
    assert_eq!(sibling_list_mut(&mut tree, ShapeId(4)).map(|v| ids(v)), Some(vec![3, 4]));
    assert_eq!(sibling_list_mut(&mut tree, ShapeId(5)).map(|v| ids(v)), Some(vec![5]));
    assert!(sibling_list_mut(&mut tree, ShapeId(9)).is_none());
}

#[test]
fn ink_width_follows_pressure_and_keeps_the_old_placeholder() {
    assert!(ink_pressure_is_legacy(&[(0.0, 0.0, 0.5), (1.0, 1.0, 0.5)]));
    assert!(!ink_pressure_is_legacy(&[(0.0, 0.0, 0.5), (1.0, 1.0, 1.0)]));
    assert!(!ink_pressure_is_legacy(&[]));
    assert!((ink_sample_width(8.0, 0.5, true) - 8.0).abs() < 1e-9);
    assert!((ink_sample_width(8.0, 1.0, false) - 8.0).abs() < 1e-9);
    assert!((ink_sample_width(8.0, 0.25, false) - 2.0).abs() < 1e-9);
    let floor = ink_sample_width(8.0, 0.0, false);
    assert!((floor - 0.64).abs() < 1e-4, "a light touch stays visible, got {floor}");
    assert!((ink_sample_width(8.0, f32::NAN, false) - 8.0).abs() < 1e-9);
}

#[test]
fn table_text_takes_the_masters_other_style_and_shapes_the_default_text_style() {
    // PowerPoint for Mac, with an otherStyle of 14 pt, a defaultTextStyle of 26 pt and a 36 pt
    // bodyStyle: a table cell's text is 14 pt, also in a table placed in a content placeholder; a
    // shape's and a text box's is 26 pt.
    let mut p = Presentation::default();
    let size = |pt: f64| crate::text::LevelStyle { run: RunProps { size: Some(pt), ..Default::default() }, ..Default::default() };
    p.default_text_style.set(0, size(26.0));
    std::sync::Arc::make_mut(&mut p.masters[0]).other_style.set(0, size(14.0));
    std::sync::Arc::make_mut(&mut p.masters[0]).body_style.set(0, size(36.0));
    let s = p.slides[0].clone();
    let ctx = Ctx::for_slide(&p, &s).unwrap();
    let para = Paragraph::default();
    let pt = |sh: &Shape| resolve::run(&ctx, sh, &para, &RunProps::default()).size;
    let body = crate::text::TextBody::from_text("Cell");
    assert_eq!(pt(&Shape::table_cell(body.clone())), Some(14.0), "a table cell");
    let table = Shape { kind: ShapeKind::Table(Table::default()), ..Default::default() };
    assert_eq!(pt(&table), Some(14.0), "the table itself (its formatting state)");
    let in_placeholder = Shape { ph: Some(Placeholder { kind: PhType::Obj, idx: 1, ..Default::default() }), ..table };
    assert_eq!(pt(&in_placeholder), Some(14.0), "a table in a content placeholder");
    assert_eq!(pt(&Shape { text: Some(body.clone()), ..Default::default() }), Some(26.0), "a shape");
    assert_eq!(pt(&Shape { text: Some(body), text_box: true, ..Default::default() }), Some(26.0), "a text box");
}

#[test]
fn placeholders_do_not_inherit_the_presentation_default_text_style() {
    // A bold `defaultTextStyle` over a master body style that leaves bold unset: a body
    // placeholder stays regular, as in PowerPoint, while a text box and a table cell still take the default.
    let mut p = Presentation::default();
    let bold = crate::text::LevelStyle { run: RunProps { bold: Some(true), ..Default::default() }, ..Default::default() };
    p.default_text_style.set(0, bold);
    let s = p.slides[0].clone();
    let ctx = Ctx::for_slide(&p, &s).unwrap();
    let body = Shape { ph: Some(Placeholder { kind: PhType::Body, idx: 1, ..Default::default() }), ..Default::default() };
    assert_eq!(resolve::level_style(&ctx, &body, 0).run.bold, Some(false), "a body placeholder");
    let text_box = Shape { text: Some(TextBody::from_text("Text")), text_box: true, ..Default::default() };
    assert_eq!(resolve::level_style(&ctx, &text_box, 0).run.bold, Some(true), "a text box");
    let cell = Shape::table_cell(TextBody::from_text("Cell"));
    assert_eq!(resolve::level_style(&ctx, &cell, 0).run.bold, Some(true), "a table cell, under an other-text style that leaves bold unset");
}

#[test]
fn only_web_and_mail_links_are_safe_to_open() {
    use crate::text::safe_url;
    for url in ["https://example.com", " HTTP://example.com/x", "mailto:someone@example.com"] {
        assert!(safe_url(url), "{url}");
    }
    let refused = [
        "https://",
        "mailto:",
        "file:///C:/notes.pdf",
        "notes.pdf",
        "javascript:alert(1)",
        "ms-msdt:/id PCWDiagnostic",
        "ldap://attacker.example/x",
        "//attacker.example/share",
        "\\\\attacker.example\\share",
        "smb://attacker.example/share",
        "search-ms:query=x",
    ];
    for url in refused {
        assert!(!safe_url(url), "{url}");
    }
}

#[test]
fn colour_alpha_follows_alpha_mod_and_off() {
    use deckcraft_color::{ColorTransform, Rgba};
    let base = || ColorRef::rgb(Rgba::rgb(1, 2, 3));
    let mod_half = base().with(ColorTransform::AlphaMod(50000));
    assert!((mod_half.alpha() - 0.5).abs() < 1e-9, "{}", mod_half.alpha());
    let off = base().with(ColorTransform::AlphaOff(-50000));
    assert!((off.alpha() - 0.5).abs() < 1e-9, "{}", off.alpha());
    let both = base().with(ColorTransform::Alpha(40000)).with(ColorTransform::AlphaMod(50000));
    assert!((both.alpha() - 0.2).abs() < 1e-9, "{}", both.alpha());
}

#[test]
fn hide_during_show_keeps_audio_hidden_while_playing() {
    let clip = |video: bool, hide_while_not_playing: bool| MediaClip { video, hide_while_not_playing, ..Default::default() };
    // Audio with the flag set stays hidden both idle and playing (#1659).
    assert!(clip(false, true).hidden_during_show(false), "audio, flagged, idle");
    assert!(clip(false, true).hidden_during_show(true), "audio, flagged, playing");
    // Video with the flag set hides only while not playing.
    assert!(clip(true, true).hidden_during_show(false), "video, flagged, idle");
    assert!(!clip(true, true).hidden_during_show(true), "video, flagged, playing");
    // Without the flag nothing is hidden.
    assert!(!clip(false, false).hidden_during_show(false), "audio, unflagged, idle");
    assert!(!clip(false, false).hidden_during_show(true), "audio, unflagged, playing");
    assert!(!clip(true, false).hidden_during_show(false), "video, unflagged, idle");
    assert!(!clip(true, false).hidden_during_show(true), "video, unflagged, playing");
}
