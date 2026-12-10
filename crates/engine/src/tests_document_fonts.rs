use std::sync::Arc;

use deckcraft_model::text::{Align, Anchor, AutoFit, Bullet, TextBody};
use deckcraft_model::{ColorRef, EmbeddedFont, Fill, Presentation, Rgba, Shape, ShapeId, Xfrm};
use serde_json::json;

use crate::{DocState, Session, cmd};

const FAMILY: &str = "DeckCraft ScopeA";
const FONT_REFS: [&str; 4] = [FAMILY, "+mn-lt", "+mj-lt", FAMILY];

/// Derive two faces from the contributor-original CC0 fixture, without adding assets or
/// registering a font directly. The private test family also avoids other parallel tests.
fn font_bytes(advance: u16) -> Vec<u8> {
    let mut bytes = include_bytes!("../../fonts/tests/fixtures/legacy-regular.ttf").to_vec();
    for (from, to) in [
        (b"DeckCraft Legacy".to_vec(), FAMILY.as_bytes().to_vec()),
        ("DeckCraft Legacy".encode_utf16().flat_map(u16::to_be_bytes).collect(), FAMILY.encode_utf16().flat_map(u16::to_be_bytes).collect()),
    ] {
        assert_eq!(from.len(), to.len());
        let offsets: Vec<_> = bytes.windows(from.len()).enumerate().filter_map(|(i, s)| (s == from).then_some(i)).collect();
        assert!(!offsets.is_empty());
        for offset in offsets {
            bytes[offset..offset + to.len()].copy_from_slice(&to);
        }
    }
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let hmtx = (0..tables).map(|i| 12 + 16 * i).find(|&r| &bytes[r..r + 4] == b"hmtx").unwrap();
    let offset = u32::from_be_bytes(bytes[hmtx + 8..hmtx + 12].try_into().unwrap()) as usize;
    // Glyph 1 is A; its outline is unchanged, only its advance differs (1000 units/em).
    bytes[offset + 4..offset + 6].copy_from_slice(&advance.to_be_bytes());
    bytes
}

fn deck(advance: Option<u16>) -> String {
    let mut p = Presentation::default();
    for master in &mut p.masters {
        let master = Arc::make_mut(master);
        master.shapes.clear();
        for layout in &mut master.layouts {
            layout.shapes.clear();
        }
        for set in [&mut master.theme.fonts.major, &mut master.theme.fonts.minor] {
            set.latin = FAMILY.into();
            set.ea = FAMILY.into();
            set.cs = FAMILY.into();
        }
    }
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.shapes.clear();
    slide.show_master_shapes = false;
    for (i, font) in FONT_REFS.iter().enumerate() {
        let mut body = TextBody::from_text("AAA");
        body.body.inset_l = Some(0.0);
        body.body.inset_r = Some(0.0);
        body.body.inset_t = Some(0.0);
        body.body.inset_b = Some(0.0);
        body.body.anchor = Some(Anchor::Top);
        body.body.autofit = Some(AutoFit::None);
        let para = &mut body.paragraphs[0];
        para.props.align = Some(Align::Left);
        para.props.bullet = Some(Bullet::None);
        if i == 3 {
            para.props.bullet = Some(Bullet::Char { char: "A".into() });
            para.props.bullet_font = Some(FAMILY.into());
            para.props.bullet_size = Some(1.0);
            para.props.margin_left = Some(40.0);
            para.props.indent = Some(-40.0);
        }
        let props = &mut para.runs[0].props;
        props.font = Some((*font).into());
        props.font_ea = Some(FAMILY.into());
        props.font_cs = Some(FAMILY.into());
        props.font_sym = Some(FAMILY.into());
        props.size = Some(40.0);
        props.bold = Some(false);
        props.italic = Some(false);
        props.fill = Some(Fill::solid(ColorRef::rgb(Rgba::BLACK)));
        slide.shapes.push(Shape {
            id: ShapeId(100 + i as u32),
            name: format!("font-reference-{i}"),
            xfrm: Some(Xfrm::new(20.0, 20.0 + 80.0 * i as f64, 400.0, 70.0)),
            fill: Some(Fill::None),
            text: Some(body),
            text_box: true,
            ..Default::default()
        });
    }
    if let Some(advance) = advance {
        let id = p.add_media("scope.ttf", "font/ttf", font_bytes(advance)).unwrap();
        p.embedded_fonts.push(EmbeddedFont { typeface: FAMILY.into(), regular: Some(id), ..Default::default() });
    }
    cmd::base64_encode(&cmd::file::save_bytes(&p, "pptx").unwrap())
}

fn open(s: &mut Session, name: &str, data: &str) -> usize {
    let result = s.execute("file.openBytes", &json!({"name": name, "data": data})).unwrap();
    assert_eq!(result["missingFonts"], json!([]), "{name}: {result}");
    let st = s.doc().unwrap();
    assert!(st.missing_fonts.is_empty());
    assert!(!st.is_dirty(), "installing an embedded font must not dirty {name}");
    s.active_index().unwrap()
}

fn assert_original_names(st: &DocState) {
    let p = &st.doc;
    let fonts = &p.masters[0].theme.fonts;
    for set in [&fonts.major, &fonts.minor] {
        assert_eq!(set.latin, FAMILY);
        assert_eq!(set.ea, FAMILY);
        assert_eq!(set.cs, FAMILY);
    }
    assert_eq!(p.embedded_fonts[0].typeface, FAMILY);
    assert_eq!(p.slides[0].shapes.len(), FONT_REFS.len());
    for (shape, expected) in p.slides[0].shapes.iter().zip(FONT_REFS) {
        let para = &shape.text.as_ref().unwrap().paragraphs[0];
        let props = &para.runs[0].props;
        assert_eq!(props.font.as_deref(), Some(expected));
        assert_eq!(props.font_ea.as_deref(), Some(FAMILY));
        assert_eq!(props.font_cs.as_deref(), Some(FAMILY));
        assert_eq!(props.font_sym.as_deref(), Some(FAMILY));
    }
    let bullet = &p.slides[0].shapes[3].text.as_ref().unwrap().paragraphs[0].props;
    assert_eq!(bullet.bullet_font.as_deref(), Some(FAMILY));
}

fn assert_rendered_advances(st: &DocState, advance: u16) -> Vec<u8> {
    assert_original_names(st);
    let placed = deckcraft_render::place_slide(&st.doc, 0);
    assert_eq!(placed.texts.len(), FONT_REFS.len());
    let expected = f64::from(advance) * 40.0 / 1000.0;
    for (i, text) in placed.texts.iter().enumerate() {
        let layout = &text.layout;
        assert_eq!(layout.lines.len(), 1, "reference {}", FONT_REFS[i]);
        let line = &layout.lines[0];
        assert!(
            (line.extent.1 - line.extent.0 - 3.0 * expected).abs() < 0.01,
            "reference {}: {:?}, expected {}",
            FONT_REFS[i],
            line.extent,
            3.0 * expected
        );
        let glyphs: Vec<_> = layout.runs.iter().filter(|r| !r.cells.is_empty()).flat_map(|r| &r.glyphs).collect();
        assert_eq!(glyphs.len(), 3);
        for pair in glyphs.windows(2) {
            assert!((pair[1].1 - pair[0].1 - expected).abs() < 0.01, "reference {}: {glyphs:?}", FONT_REFS[i]);
        }
        if i == 3 {
            let bullet = layout.runs.iter().find(|r| r.cells.is_empty()).expect("rendered bullet");
            assert_eq!(bullet.glyphs.len(), 1);
            let width = bullet.face.advance(bullet.glyphs[0].0) * bullet.size / bullet.face.upem;
            assert!((width - expected).abs() < 0.01, "embedded bullet face: {width} vs {expected}");
        }
    }
    let image = deckcraft_render::render_slide(&st.doc, 0, &deckcraft_render::RenderOpts::default());
    assert!(
        image.pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 0 && px[0] < 64 && px[1] < 64 && px[2] < 64),
        "the embedded squares must actually be painted"
    );
    image.pixels
}

#[test]
fn repeated_embedded_font_install_reuses_faces() {
    let mut s = Session::new();
    let bytes = deck(Some(710));
    open(&mut s, "first.pptx", &bytes);
    let first = s.doc().unwrap().doc.clone();
    let face_ids = |doc: &Presentation| {
        deckcraft_render::place_slide(doc, 0).texts.iter().flat_map(|text| text.layout.runs.iter().map(|run| run.face.id())).collect::<Vec<_>>()
    };
    let expected = face_ids(&first);
    assert!(!expected.is_empty());
    for name in ["second.pptx", "third.pptx"] {
        open(&mut s, name, &bytes);
        let reloaded = &s.doc().unwrap().doc;
        assert_eq!(reloaded.font_aliases, first.font_aliases, "identical embedded content must reuse its private aliases");
        assert_eq!(face_ids(reloaded), expected, "reopening must not allocate another loaded face");
    }
    let adopted = DocState::new((*first).clone(), None, "Adopted".into());
    assert_eq!(adopted.doc.font_aliases, first.font_aliases);
    assert_eq!(face_ids(&adopted.doc), expected, "constructing a document from the same content must reuse loaded faces too");
}

/// Content, media bytes and runtime aliases must travel together in a single undo step.
fn assert_one_paste_undo_redo(s: &mut Session, before: &Arc<Presentation>, after: &Arc<Presentation>) {
    assert_ne!(before.as_ref(), after.as_ref());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.as_ref(), before.as_ref(), "one undo must restore the entire pre-paste presentation");
    assert_eq!(s.doc().unwrap().doc.font_aliases, before.font_aliases);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.as_ref(), after.as_ref(), "one redo must restore pasted content and every imported font resource");
    assert_eq!(s.doc().unwrap().doc.font_aliases, after.font_aliases);
}

#[test]
fn opening_two_decks_isolates_embedded_font_metrics_and_preserves_saved_names() {
    let mut s = Session::new();
    let first = open(&mut s, "narrow.pptx", &deck(Some(700)));
    let narrow = assert_rendered_advances(s.doc().unwrap(), 700);
    let second = open(&mut s, "wide.pptx", &deck(Some(900)));
    let wide = assert_rendered_advances(s.doc().unwrap(), 900);
    assert_ne!(narrow, wide, "different advances must change the raster, not just a font lookup result");
    s.set_active(first);
    assert_eq!(assert_rendered_advances(s.doc().unwrap(), 700), narrow, "opening another deck must not change the first deck");

    for (document, advance) in [(first, 700), (second, 900)] {
        for format in ["deckcraft", "pptx"] {
            s.set_active(document);
            let saved = s.execute("file.saveBytes", &json!({"format": format})).unwrap();
            open(&mut s, &format!("roundtrip.{format}"), saved["data"].as_str().unwrap());
            assert_rendered_advances(s.doc().unwrap(), advance);
        }
    }
    s.set_active(first);
    assert_eq!(assert_rendered_advances(s.doc().unwrap(), 700), narrow);
    s.set_active(second);
    assert_eq!(assert_rendered_advances(s.doc().unwrap(), 900), wide);

    // A third document that names the same family but does not embed it must not borrow either
    // deck's private face, or silently stop reporting that the original family is missing.
    let result = s.execute("file.openBytes", &json!({"name": "unembedded.pptx", "data": deck(None)})).unwrap();
    assert_eq!(result["missingFonts"], json!([FAMILY]));
    assert_eq!(s.doc().unwrap().missing_fonts, vec![FAMILY.to_string()]);
    assert!(!s.doc().unwrap().is_dirty());
}

/// Append a replacement SFNT table; the original fixture's outlines and all other tables stay.
fn replace_table(bytes: &mut Vec<u8>, tag: &[u8; 4], table: &[u8]) {
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let record = (0..tables).map(|i| 12 + 16 * i).find(|&r| &bytes[r..r + 4] == tag).unwrap();
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    let offset = bytes.len() as u32;
    bytes.extend_from_slice(table);
    bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    bytes[record + 12..record + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
}

/// Remap the CC0 square to exactly the requested characters. In particular, the synthetic
/// Symbol face has only Greek Alpha: U+F041 must use Symbol's Unicode remapping, not a PUA cmap.
fn slot_font(family: &str, advance: u16, characters: &[u32], semibold: bool) -> Vec<u8> {
    let mut bytes = if semibold {
        include_bytes!("../../fonts/tests/fixtures/legacy-semibold.ttf").to_vec()
    } else {
        include_bytes!("../../fonts/tests/fixtures/legacy-regular.ttf").to_vec()
    };
    let style = if semibold { "Semibold" } else { "Regular" };
    let mut names = vec![0; 6 + 4 * 12];
    names[2..4].copy_from_slice(&4_u16.to_be_bytes());
    names[4..6].copy_from_slice(&(54_u16).to_be_bytes());
    for (i, (id, text)) in [(1_u16, family), (2, style), (16, family), (17, style)].into_iter().enumerate() {
        let value: Vec<_> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let offset = (names.len() - 54) as u16;
        let record = 6 + 12 * i;
        for (j, value) in [3_u16, 1, 0x0409, id, value.len() as u16, offset].into_iter().enumerate() {
            names[record + 2 * j..record + 2 * j + 2].copy_from_slice(&value.to_be_bytes());
        }
        names.extend_from_slice(&value);
    }
    replace_table(&mut bytes, b"name", &names);
    // One Windows UCS-4 format-12 subtable, with one single-character group per mapping.
    let mut cmap = Vec::new();
    for value in [0_u16, 1, 3, 10] {
        cmap.extend_from_slice(&value.to_be_bytes());
    }
    cmap.extend_from_slice(&12_u32.to_be_bytes());
    cmap.extend_from_slice(&12_u16.to_be_bytes());
    cmap.extend_from_slice(&0_u16.to_be_bytes());
    for value in [16 + 12 * characters.len() as u32, 0, characters.len() as u32] {
        cmap.extend_from_slice(&value.to_be_bytes());
    }
    for &character in characters {
        for value in [character, character, 1] {
            cmap.extend_from_slice(&value.to_be_bytes());
        }
    }
    replace_table(&mut bytes, b"cmap", &cmap);
    let mut hmtx = Vec::new();
    for value in [500_u16, 0, advance, 100] {
        hmtx.extend_from_slice(&value.to_be_bytes());
    }
    replace_table(&mut bytes, b"hmtx", &hmtx);
    bytes
}

#[test]
fn embedded_fonts_resolve_script_slots_symbol_remapping_and_bold_style() {
    const LATIN: &str = "DeckCraft Slot Latin";
    const EA: &str = "DeckCraft Slot EastAsian";
    const CS: &str = "DeckCraft Slot Complex";
    let mut p = Presentation::default();
    for master in &mut p.masters {
        let master = Arc::make_mut(master);
        master.shapes.clear();
        for layout in &mut master.layouts {
            layout.shapes.clear();
        }
        master.theme.fonts.minor.latin = LATIN.into();
        master.theme.fonts.minor.ea = EA.into();
        master.theme.fonts.minor.cs = CS.into();
        master.theme.fonts.minor.scripts.clear();
    }
    for (family, advance, characters, bold) in [
        (LATIN, 400, &[0x0041][..], false),
        (LATIN, 850, &[0x0041][..], true),
        (EA, 780, &[0x4E00][..], false),
        (CS, 930, &[0x0627][..], false),
        ("Symbol", 1050, &[0x0391][..], false),
    ] {
        let id = p.add_media(&format!("slot-{advance}.ttf"), "font/ttf", slot_font(family, advance, characters, bold)).unwrap();
        if bold {
            p.embedded_fonts.iter_mut().find(|font| font.typeface == family).unwrap().bold = Some(id);
        } else {
            p.embedded_fonts.push(EmbeddedFont { typeface: family.into(), regular: Some(id), ..Default::default() });
        }
    }
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.shapes.clear();
    slide.show_master_shapes = false;
    for (i, text) in ["AA", "AA", "一一", "اا", "\u{F041}\u{F041}"].into_iter().enumerate() {
        let mut body = TextBody::from_text(text);
        body.body.autofit = Some(AutoFit::None);
        body.body.anchor = Some(Anchor::Top);
        let para = &mut body.paragraphs[0];
        para.props.align = Some(Align::Left);
        para.props.bullet = Some(Bullet::None);
        let props = &mut para.runs[0].props;
        props.font = Some(LATIN.into());
        props.font_ea = Some("+mn-ea".into());
        props.font_cs = Some("+mn-cs".into());
        props.font_sym = Some("Symbol".into());
        props.bold = Some(i == 1);
        props.italic = Some(false);
        props.size = Some(40.0);
        props.fill = Some(Fill::solid(ColorRef::rgb(Rgba::BLACK)));
        slide.shapes.push(Shape {
            id: ShapeId(200 + i as u32),
            name: format!("font-slot-{i}"),
            xfrm: Some(Xfrm::new(20.0, 20.0 + 80.0 * i as f64, 400.0, 70.0)),
            fill: Some(Fill::None),
            text: Some(body),
            text_box: true,
            ..Default::default()
        });
    }
    let mut s = Session::new();
    let data = cmd::base64_encode(&cmd::file::save_bytes(&p, "pptx").unwrap());
    open(&mut s, "font-slots.pptx", &data);
    let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
    assert_eq!(placed.texts.len(), 5);
    for ((text, advance), label) in placed.texts.iter().zip([400, 850, 780, 930, 1050]).zip(["regular", "bold", "EA", "CS", "Symbol"]) {
        let layout = &text.layout;
        assert_eq!(layout.lines.len(), 1, "{label}");
        let width = layout.lines[0].extent.1 - layout.lines[0].extent.0;
        let expected = 2.0 * f64::from(advance) * 40.0 / 1000.0;
        assert!((width - expected).abs() < 0.01, "{label}: width {width}, expected {expected}");
        let runs: Vec<_> = layout.runs.iter().filter(|run| !run.cells.is_empty()).collect();
        assert_eq!(runs.iter().map(|run| run.glyphs.len()).sum::<usize>(), 2, "{label}");
        assert!(runs.iter().flat_map(|run| &run.glyphs).all(|glyph| glyph.0 == 1), "{label}: draw the embedded square, not a fallback or .notdef");
        assert!(runs.iter().all(|run| !run.fake_bold), "{label}: select the embedded weight, not synthetic bold");
    }
    let image = deckcraft_render::render_slide(&s.doc().unwrap().doc, 0, &deckcraft_render::RenderOpts::default());
    // Every row, including the PUA Symbol row, must paint its two real embedded outlines.
    for row in 0..5 {
        let painted = (20 + 80 * row..90 + 80 * row)
            .any(|y| (20..420).any(|x| image.straight_at(x, y).is_some_and(|px| px[3] > 0 && px[0] < 64 && px[1] < 64 && px[2] < 64)));
        assert!(painted, "font slot row {row} must actually be rendered");
    }
}

#[test]
fn pasting_picture_keeps_source_document_embedded_font() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    let destination = open(&mut s, "destination.pptx", &deck(Some(900)));
    s.set_active(source);
    let st = s.doc().unwrap();
    let expected = deckcraft_render::render_shape(&st.doc, st.current_slide().unwrap(), ShapeId(100), 2.0).unwrap().to_png();
    s.execute("edit.select", &json!({"ids": [100]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    let result = s.execute("edit.pasteSpecial", &json!({"as": "picture"})).unwrap();
    let id = ShapeId(result["id"].as_u64().or_else(|| result["ids"][0].as_u64()).unwrap() as u32);
    let st = s.doc().unwrap();
    let deckcraft_model::ShapeKind::Picture { fill } = &st.shape(id).unwrap().kind else { panic!("expected pasted picture") };
    assert_eq!(*st.doc.media(fill.media).unwrap().data, expected, "picture must retain the copied document's glyph advances");
}

#[test]
fn pasted_shapes_keep_source_only_embedded_families() {
    for (mode, id) in [("destinationTheme", 100), ("keepSource", 101)] {
        let mut s = Session::new();
        let source = open(&mut s, "source.pptx", &deck(Some(700)));
        s.execute("file.new", &json!({})).unwrap();
        let destination = s.active_index().unwrap();
        s.set_active(source);
        s.execute("edit.select", &json!({"ids": [id]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.set_active(destination);
        let before = s.doc().unwrap().doc.clone();
        s.execute("edit.pasteSpecial", &json!({"as": mode})).unwrap();
        let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
        let line = &placed.texts.last().unwrap().layout.lines[0];
        assert!((line.extent.1 - line.extent.0 - 84.0).abs() < 0.01, "{mode}: pasted explicit font must keep its advances");
        let after = s.doc().unwrap().doc.clone();
        assert_eq!(after.slides[0].shapes.len(), before.slides[0].shapes.len() + 1);
        assert_eq!(after.embedded_fonts.len(), before.embedded_fonts.len() + 1);
        assert!(!after.font_aliases.is_empty());
        let face = after.embedded_fonts.last().unwrap().regular.unwrap();
        assert_eq!(after.media(face).unwrap().data, s.clipboard.source_font_media[0].data);
        assert_one_paste_undo_redo(&mut s, &before, &after);
        for format in ["deckcraft", "pptx"] {
            let bytes = cmd::file::save_bytes(&s.doc().unwrap().doc, format).unwrap();
            open(&mut s, &format!("pasted.{format}"), &cmd::base64_encode(&bytes));
            let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
            let line = &placed.texts.last().unwrap().layout.lines[0];
            assert!((line.extent.1 - line.extent.0 - 84.0).abs() < 0.01, "{mode}/{format}: retained source-only face must survive save and reopen");
        }
    }
}

#[test]
fn pasted_shapes_keep_the_destinations_existing_embedded_family() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    let destination = open(&mut s, "destination.pptx", &deck(Some(900)));
    s.set_active(source);
    s.execute("edit.select", &json!({"ids": [100]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
    let line = &placed.texts.last().unwrap().layout.lines[0];
    assert!((line.extent.1 - line.extent.0 - 108.0).abs() < 0.01, "an existing destination family must not be overwritten");
    assert_eq!(s.doc().unwrap().doc.embedded_fonts.len(), 1);
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.font_aliases, before.font_aliases);
    assert_eq!(after.embedded_fonts, before.embedded_fonts);
    assert_eq!(after.media.len(), before.media.len());
    assert_one_paste_undo_redo(&mut s, &before, &after);
}

#[test]
fn rich_text_paste_fits_using_the_retained_embedded_font() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    let mut p = Presentation::default();
    let mut body = TextBody::from_text("");
    body.body.autofit = Some(AutoFit::Shape);
    body.body.wrap = Some(false);
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.shapes.clear();
    slide.shapes.push(Shape {
        id: ShapeId(200),
        text: Some(body),
        text_box: true,
        xfrm: Some(Xfrm::new(20.0, 20.0, 30.0, 30.0)),
        ..Default::default()
    });
    s.add_document(DocState::new(p, None, "Destination".into()));
    let destination = s.active_index().unwrap();
    s.set_active(source);
    s.execute("text.edit", &json!({"id": 100})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    s.execute("text.edit", &json!({"id": 200})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.slides[0].shapes[0].text.as_ref().unwrap().text(), "AAA");
    assert_eq!(after.embedded_fonts.len(), 1);
    assert!(!after.font_aliases.is_empty());
    let font = &after.embedded_fonts[0];
    assert_eq!(after.media(font.regular.unwrap()).unwrap().data, s.clipboard.source_font_media[0].data);
    assert_one_paste_undo_redo(&mut s, &before, &after);
    let fitted = s.doc().unwrap().shape(ShapeId(200)).unwrap().xfrm.unwrap();
    cmd::text::fit_text_box(&mut s, ShapeId(200)).unwrap();
    let refitted = s.doc().unwrap().shape(ShapeId(200)).unwrap().xfrm.unwrap();
    assert!((fitted.w - refitted.w).abs() < 0.01, "paste must fit once with the actual face, not retain fallback dimensions");
}

#[test]
fn shape_and_rich_text_paste_match_padded_font_family_names() {
    let mut source = Presentation::default();
    let family = format!("  {}  ", FAMILY.to_ascii_lowercase());
    let mut body = TextBody::from_text("AAA");
    body.paragraphs[0].runs[0].props.font = Some(family.clone());
    Arc::make_mut(&mut source.slides[0]).shapes = vec![Shape { id: ShapeId(100), text: Some(body), ..Default::default() }];
    let bytes = font_bytes(700);
    let media = source.add_media("padded.ttf", "font/ttf", bytes.clone()).unwrap();
    source.embedded_fonts.push(EmbeddedFont { typeface: FAMILY.into(), regular: Some(media), ..Default::default() });

    for (copy_text, edit_text) in [(false, false), (false, true), (true, true)] {
        let mut s = Session::new();
        s.add_document(DocState::new(source.clone(), None, "Source".into()));
        if copy_text {
            s.execute("text.edit", &json!({"id": 100})).unwrap();
            s.execute("text.selectAll", &json!({})).unwrap();
        } else {
            s.execute("edit.select", &json!({"ids": [100]})).unwrap();
        }
        s.execute("edit.copy", &json!({})).unwrap();

        let mut destination = Presentation::default();
        Arc::make_mut(&mut destination.slides[0]).shapes =
            vec![Shape { id: ShapeId(200), text: Some(TextBody::from_text("")), ..Default::default() }];
        s.add_document(DocState::new(destination, None, "Destination".into()));
        if edit_text {
            s.execute("text.edit", &json!({"id": 200})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        s.execute("edit.paste", &json!({})).unwrap();
        let after = s.doc().unwrap().doc.clone();
        assert_eq!(after.slides[0].shapes.len(), if copy_text { 1 } else { 2 });
        let pasted = after.slides[0].shapes.last().unwrap().text.as_ref().unwrap();
        assert_eq!(pasted.text(), "AAA");
        assert_eq!(pasted.paragraphs[0].runs[0].props.font.as_deref(), Some(family.as_str()));
        let font = after.embedded_fonts.iter().find(|font| font.typeface == FAMILY).expect("padded names must retain the matching embedded font");
        assert_eq!(after.media(font.regular.unwrap()).unwrap().data.as_slice(), bytes.as_slice());
        assert_one_paste_undo_redo(&mut s, &before, &after);
    }
}

#[test]
fn pasting_shape_to_notes_as_plain_text_does_not_import_its_font() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    s.execute("file.openBytes", &json!({"name": "unembedded.pptx", "data": deck(None)})).unwrap();
    let destination = s.active_index().unwrap();
    s.set_active(source);
    s.execute("edit.select", &json!({"ids": [100]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    s.execute("slide.notes", &json!({"text": "AAA"})).unwrap();
    s.execute("text.edit", &json!({"notes": true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.embedded_fonts.is_empty(), "plain text must not change the destination's existing family resolution");
    assert!(s.doc().unwrap().doc.font_aliases.is_empty());
    assert_eq!(s.doc().unwrap().doc.media.len(), before.media.len());
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.slides[0].notes.text(), "AAAAAA");
    assert_one_paste_undo_redo(&mut s, &before, &after);
}

#[test]
fn pasted_slide_fonts_follow_the_resulting_layout_not_the_current_slide() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    let source_layout = s.doc().unwrap().doc.slides[0].layout;
    let mut p = Presentation::default();
    let mut other = (*p.masters[0]).clone();
    other.id = deckcraft_model::MasterId(9001);
    other.theme.fonts.minor.latin = FAMILY.into();
    other.layouts[0].id = source_layout;
    other.shapes.clear();
    other.layouts[0].shapes.clear();
    let first = Arc::make_mut(&mut p.masters[0]);
    first.layouts[0].id = deckcraft_model::LayoutId(9000);
    first.shapes.clear();
    first.layouts[0].shapes.clear();
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.layout = deckcraft_model::LayoutId(9000);
    slide.shapes.clear();
    p.masters.push(Arc::new(other));
    s.add_document(DocState::new(p, None, "Multi-master destination".into()));
    let destination = s.active_index().unwrap();
    s.set_active(source);
    s.edit(|doc, _| {
        let slide = Arc::make_mut(&mut doc.slides[0]);
        slide.shapes.retain(|shape| shape.id == ShapeId(101));
        let props = &mut slide.shapes[0].text.as_mut().unwrap().paragraphs[0].runs[0].props;
        props.font_ea = None;
        props.font_cs = None;
        props.font_sym = None;
        Ok(())
    })
    .unwrap();
    s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
    s.set_active(destination);
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 1);
    let line = &placed.texts[0].layout.lines[0];
    assert!((line.extent.1 - line.extent.0 - 84.0).abs() < 0.01, "the copied slide's retained layout resolves its theme font");
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.slides.len(), before.slides.len() + 1);
    assert_eq!(after.embedded_fonts.len(), 1);
    assert!(!after.font_aliases.is_empty());
    assert_eq!(after.media(after.embedded_fonts[0].regular.unwrap()).unwrap().data, s.clipboard.source_font_media[0].data);
    assert_one_paste_undo_redo(&mut s, &before, &after);
}

#[test]
fn pasted_slides_retain_fonts_used_only_in_speaker_notes() {
    let mut source = Presentation::default();
    let slide = Arc::make_mut(&mut source.slides[0]);
    slide.shapes.clear();
    slide.notes = TextBody::from_text("AAA");
    slide.notes.paragraphs[0].runs[0].props.font = Some(FAMILY.into());
    let bytes = font_bytes(700);
    let media = source.add_media("notes.ttf", "font/ttf", bytes.clone()).unwrap();
    source.embedded_fonts.push(EmbeddedFont { typeface: FAMILY.into(), regular: Some(media), ..Default::default() });

    let mut s = Session::new();
    s.add_document(DocState::new(source, None, "Notes-only font".into()));
    let source = s.active_index().unwrap();
    s.execute("file.new", &json!({})).unwrap();
    let destination = s.active_index().unwrap();
    s.set_active(source);
    s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
    s.set_active(destination);
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    let after = s.doc().unwrap().doc.clone();
    assert_eq!(after.slides.len(), before.slides.len() + 1);
    let assert_notes_font = |p: &Presentation| {
        let notes = &p.slides.last().unwrap().notes;
        assert_eq!(notes.text(), "AAA");
        assert_eq!(notes.paragraphs[0].runs[0].props.font.as_deref(), Some(FAMILY));
        let font = p.embedded_fonts.iter().find(|font| font.typeface == FAMILY).expect("notes-only font must be retained");
        assert_eq!(p.media(font.regular.unwrap()).unwrap().data.as_slice(), bytes.as_slice());
    };
    assert_notes_font(&after);
    assert_one_paste_undo_redo(&mut s, &before, &after);
    for format in ["deckcraft", "pptx"] {
        let saved = cmd::file::save_bytes(&s.doc().unwrap().doc, format).unwrap();
        open(&mut s, &format!("notes.{format}"), &cmd::base64_encode(&saved));
        assert_notes_font(&s.doc().unwrap().doc);
    }
}

#[test]
fn rich_text_paste_into_notes_retains_the_font_inherited_from_the_body_placeholder() {
    use deckcraft_model::text::{LevelStyle, RunProps};
    use deckcraft_model::{PhType, Placeholder};

    let mut source = Presentation::default();
    Arc::make_mut(&mut source.slides[0]).notes = TextBody::from_text("AAA");
    let bytes = font_bytes(700);
    let media = source.add_media("notes.ttf", "font/ttf", bytes.clone()).unwrap();
    source.embedded_fonts.push(EmbeddedFont { typeface: FAMILY.into(), regular: Some(media), ..Default::default() });

    let mut destination = Presentation::default();
    let mut master = (*destination.masters[0]).clone();
    let mut body = TextBody::default();
    body.list_style.set(0, LevelStyle { run: RunProps { font: Some(FAMILY.into()), ..Default::default() }, ..Default::default() });
    master.shapes =
        vec![Shape { ph: Some(Placeholder { kind: PhType::Body, idx: 1, ..Default::default() }), text: Some(body), ..Default::default() }];
    destination.notes_master = Some(Arc::new(master));

    let mut s = Session::new();
    s.add_document(DocState::new(source, None, "Source".into()));
    s.execute("text.edit", &json!({"notes": true})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();

    s.add_document(DocState::new(destination, None, "Destination".into()));
    s.execute("text.edit", &json!({"notes": true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("edit.paste", &json!({})).unwrap();
    let after = s.doc().unwrap().doc.clone();
    let notes = &after.slides[0].notes;
    assert_eq!(notes.text(), "AAA");
    assert_eq!(notes.paragraphs[0].runs[0].props.font, None, "the pasted run inherits its face");
    let font = after.embedded_fonts.iter().find(|font| font.typeface == FAMILY).expect("retain the embedded font used by the notes body placeholder");
    assert_eq!(after.media(font.regular.unwrap()).unwrap().data.as_slice(), bytes.as_slice());
    assert_one_paste_undo_redo(&mut s, &before, &after);
}

#[test]
fn pasted_notes_fonts_follow_the_destination_notes_master_and_explicit_overrides() {
    use deckcraft_model::resolve::{Ctx, Owner};
    use deckcraft_model::text::{LevelStyle, RunProps};
    use deckcraft_model::{PhType, Placeholder};

    for case in [
        "master style",
        "placeholder style",
        "master font reference is not inherited",
        "unused master font reference",
        "paragraph override",
        "run override",
        "local style override",
        "local source font",
        "different destination",
        "explicit source font",
    ] {
        let mut source = Presentation::default();
        Arc::make_mut(&mut source.masters[0]).theme.fonts.minor.latin = "Source slide font".into();
        let mut notes_master = (*source.masters[0]).clone();
        notes_master.theme.fonts.minor.latin = FAMILY.into();
        notes_master.theme.fonts.minor.ea = "Arial".into();
        notes_master.theme.fonts.minor.cs = "Arial".into();
        let inherited = RunProps {
            font: Some("+mn-lt".into()),
            font_ea: Some("Arial".into()),
            font_cs: Some("Arial".into()),
            font_sym: Some("Arial".into()),
            ..Default::default()
        };
        notes_master.body_style.set(0, LevelStyle { run: inherited.clone(), ..Default::default() });
        let mut placeholder = Shape {
            id: ShapeId(900),
            ph: Some(Placeholder { kind: PhType::Body, idx: 1, ..Default::default() }),
            text: Some(TextBody::default()),
            ..Default::default()
        };
        if case == "placeholder style" {
            notes_master.body_style.levels.clear();
            placeholder.text.as_mut().unwrap().list_style.set(0, LevelStyle { run: inherited, ..Default::default() });
        }
        if matches!(case, "master font reference is not inherited" | "unused master font reference") {
            notes_master.theme.fonts.major.latin = if case == "unused master font reference" { FAMILY } else { "Arial" }.into();
            placeholder.style = Some(deckcraft_model::style::ShapeStyle {
                line_ref: (0, ColorRef::rgb(Rgba::BLACK)),
                fill_ref: (0, ColorRef::rgb(Rgba::BLACK)),
                effect_ref: (0, ColorRef::rgb(Rgba::BLACK)),
                font_ref: ("major".into(), None),
            });
            if case == "unused master font reference" {
                notes_master.theme.fonts.minor.latin = "Arial".into();
            }
        }
        notes_master.shapes = vec![placeholder];
        source.notes_master = Some(Arc::new(notes_master.clone()));
        let slide = Arc::make_mut(&mut source.slides[0]);
        slide.shapes.clear();
        slide.notes = TextBody::from_text("AAA");
        let explicit = RunProps {
            font: Some(if case == "explicit source font" { FAMILY } else { "Arial" }.into()),
            font_ea: Some("Arial".into()),
            font_cs: Some("Arial".into()),
            font_sym: Some("Arial".into()),
            ..Default::default()
        };
        match case {
            "paragraph override" => slide.notes.paragraphs[0].def_props = explicit,
            "run override" | "explicit source font" => slide.notes.paragraphs[0].runs[0].props = explicit,
            "local style override" | "local source font" => {
                let mut local = explicit;
                local.font = Some(if case == "local source font" { FAMILY } else { "Arial" }.into());
                slide.notes.list_style.set(0, LevelStyle { run: local, ..Default::default() });
            }
            _ => {}
        }
        let bytes = font_bytes(700);
        let media = source.add_media("notes.ttf", "font/ttf", bytes.clone()).unwrap();
        source.embedded_fonts.push(EmbeddedFont { typeface: FAMILY.into(), regular: Some(media), ..Default::default() });
        let mut destination = Presentation::default();
        Arc::make_mut(&mut destination.masters[0]).theme.fonts.minor.latin = "Destination slide font".into();
        if matches!(case, "different destination" | "explicit source font" | "local source font") {
            notes_master.theme.fonts.minor.latin = "Arial".into();
        }
        destination.notes_master = Some(Arc::new(notes_master));
        Arc::make_mut(&mut destination.slides[0]).shapes.clear();
        let retain = matches!(
            case,
            "master style" | "placeholder style" | "master font reference is not inherited" | "explicit source font" | "local source font"
        );
        let mut s = Session::new();
        s.add_document(DocState::new(source, None, "Source notes".into()));
        let source = s.active_index().unwrap();
        s.add_document(DocState::new(destination, None, "Destination notes".into()));
        let destination = s.active_index().unwrap();
        s.set_active(source);
        s.execute("edit.copy", &json!({"scope": "slides"})).unwrap();
        s.set_active(destination);
        let before = s.doc().unwrap().doc.clone();
        s.execute("edit.paste", &json!({})).unwrap();
        let after = s.doc().unwrap().doc.clone();
        let assert_notes = |p: &Presentation| {
            let notes = &p.slides.last().unwrap().notes;
            assert_eq!(notes.text(), "AAA", "{case}");
            let master = p.notes_master.as_ref().unwrap();
            let ctx = Ctx { owner: Owner::Slide, ..Ctx::for_master(p, master) };
            let shape =
                Shape { ph: Some(Placeholder { kind: PhType::Body, idx: 1, ..Default::default() }), text: Some(notes.clone()), ..Default::default() };
            let para = &notes.paragraphs[0];
            let props = deckcraft_model::resolve::run(&ctx, &shape, para, &para.runs[0].props);
            assert_eq!(deckcraft_model::resolve::font_family(&ctx, &props), if retain { FAMILY } else { "Arial" }, "{case}");
            if retain {
                let font = p
                    .embedded_fonts
                    .iter()
                    .find(|font| font.typeface == FAMILY)
                    .unwrap_or_else(|| panic!("{case}: inherited notes font must be retained"));
                assert_eq!(p.media(font.regular.unwrap()).unwrap().data.as_slice(), bytes.as_slice(), "{case}");
            } else {
                assert!(p.embedded_fonts.is_empty(), "{case}: overridden notes-master fonts must not be imported");
            }
        };
        assert_notes(&after);
        assert_one_paste_undo_redo(&mut s, &before, &after);
        // Native notes retain local list styles; PPTX import intentionally discards them.
        let formats: &[&str] = if matches!(case, "local style override" | "local source font") { &["deckcraft"] } else { &["deckcraft", "pptx"] };
        for &format in formats {
            s.set_active(destination);
            let saved = cmd::file::save_bytes(&s.doc().unwrap().doc, format).unwrap();
            open(&mut s, &format!("notes-inheritance.{format}"), &cmd::base64_encode(&saved));
            assert_notes(&s.doc().unwrap().doc);
        }
    }
}

#[test]
fn pasted_fonts_follow_the_active_non_slide_target_theme() {
    for rich_text in [false, true] {
        for (view, params) in [
            ("view.slideMaster", json!({"master": 1})),
            ("view.slideMaster", json!({"master": 1, "layout": 0})),
            ("view.notesMaster", json!({})),
            ("view.handoutMaster", json!({})),
        ] {
            let mut s = Session::new();
            let source = open(&mut s, "source.pptx", &deck(Some(700)));
            s.edit(|doc, _| {
                let props = &mut Arc::make_mut(&mut doc.slides[0]).shapes[1].text.as_mut().unwrap().paragraphs[0].runs[0].props;
                assert_eq!(props.font.as_deref(), Some("+mn-lt"));
                props.font_ea = None;
                props.font_cs = None;
                props.font_sym = None;
                Ok(())
            })
            .unwrap();
            let mut p = Presentation::default();
            let mut other = (*p.masters[0]).clone();
            other.id = deckcraft_model::MasterId(9001);
            other.theme.fonts.minor.latin = FAMILY.into();
            other.shapes.clear();
            for (i, layout) in other.layouts.iter_mut().enumerate() {
                layout.id = deckcraft_model::LayoutId(9100 + i as u32);
                layout.shapes.clear();
            }
            p.notes_master = Some(Arc::new(other.clone()));
            p.handout_master = Some(Arc::new(other.clone()));
            p.masters.push(Arc::new(other));
            Arc::make_mut(&mut p.slides[0]).shapes.clear();
            s.add_document(DocState::new(p, None, "Non-slide destination".into()));
            let destination = s.active_index().unwrap();
            s.execute(view, &params).unwrap();
            if rich_text {
                let made = s.execute("insert.textBox", &json!({"rect": [20.0, 20.0, 400.0, 70.0], "text": ""})).unwrap();
                s.execute("text.edit", &json!({"id": made["id"]})).unwrap();
            }
            let slide_layout = s.doc().unwrap().doc.slides[0].layout;
            assert!(s.doc().unwrap().doc.masters[0].layouts.iter().any(|layout| layout.id == slide_layout));
            assert_ne!(s.doc().unwrap().doc.masters[0].theme.fonts.minor.latin, FAMILY);
            s.set_active(source);
            if rich_text {
                s.execute("text.edit", &json!({"id": 101})).unwrap();
                s.execute("text.selectAll", &json!({})).unwrap();
            } else {
                s.execute("edit.select", &json!({"ids": [101]})).unwrap();
            }
            s.execute("edit.copy", &json!({})).unwrap();
            s.set_active(destination);
            let before = s.doc().unwrap().doc.clone();
            s.execute("edit.paste", &json!({})).unwrap();
            let after = s.doc().unwrap().doc.clone();
            assert_eq!(after.slides[0].layout, slide_layout);
            assert!(after.slides[0].shapes.is_empty(), "the selected slide is not the paste target");
            assert_eq!(after.embedded_fonts.len(), 1, "{view} {params}, rich text: {rich_text}");
            assert_eq!(after.embedded_fonts[0].typeface, FAMILY);
            assert!(!after.font_aliases.is_empty());
            assert_eq!(after.media(after.embedded_fonts[0].regular.unwrap()).unwrap().data, s.clipboard.source_font_media[0].data);
            assert_one_paste_undo_redo(&mut s, &before, &after);
            if !rich_text {
                let id = s.doc().unwrap().selection.shapes[0];
                s.execute("text.edit", &json!({"id": id.0})).unwrap();
            }
            let st = s.doc().unwrap();
            let layout = cmd::text::layout_for(st, st.selection.text.as_ref().unwrap()).unwrap();
            let line = &layout.lines[0];
            assert!((line.extent.1 - line.extent.0 - 84.0).abs() < 0.01, "the target's theme must render the imported face: {view} {params}");
        }
    }
}

#[test]
fn pasted_placeholder_retains_its_inherited_embedded_font_after_detaching() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    s.edit(|doc, _| {
        let master = Arc::make_mut(&mut doc.masters[0]);
        let mut title = deckcraft_model::text::LevelStyle::default();
        title.run.font = Some(FAMILY.into());
        master.title_style.set(0, title);
        let shape = &mut Arc::make_mut(&mut doc.slides[0]).shapes[0];
        shape.ph = Some(deckcraft_model::Placeholder { kind: deckcraft_model::PhType::Title, ..Default::default() });
        let props = &mut shape.text.as_mut().unwrap().paragraphs[0].runs[0].props;
        props.font = None;
        props.font_ea = None;
        props.font_cs = None;
        props.font_sym = None;
        Ok(())
    })
    .unwrap();
    let mut destination = Presentation::default();
    let mut level = deckcraft_model::text::LevelStyle::default();
    level.run.font = Some("Unembedded default family".into());
    destination.default_text_style.set(0, level);
    let master = Arc::make_mut(&mut destination.masters[0]);
    let mut title = deckcraft_model::text::LevelStyle::default();
    title.run.font = Some("Unembedded placeholder family".into());
    master.title_style.set(0, title);
    master.shapes.clear();
    master.layouts[0].shapes.clear();
    Arc::make_mut(&mut destination.slides[0]).shapes.clear();
    s.add_document(DocState::new(destination, None, "Destination".into()));
    let destination = s.active_index().unwrap();
    s.set_active(source);
    s.execute("edit.select", &json!({"ids": [100]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    s.execute("edit.paste", &json!({})).unwrap();
    let p = &s.doc().unwrap().doc;
    assert_eq!(p.embedded_fonts[0].typeface, FAMILY);
    assert_eq!(p.media(p.embedded_fonts[0].regular.unwrap()).unwrap().data, s.clipboard.source_font_media[0].data);
    assert!(p.slides[0].shapes[0].ph.is_none());
    let placed = deckcraft_render::place_slide(p, 0);
    let line = &placed.texts[0].layout.lines[0];
    assert!(
        (line.extent.1 - line.extent.0 - 84.0).abs() < 0.01,
        "detaching must retain the source placeholder's inherited font, not the destination's default or title font"
    );
}

#[test]
fn pasted_text_retains_embedded_theme_script_family() {
    const ARABIC: &str = "DeckCraft Pasted Arabic";
    let mut source = Presentation::default();
    let id = source.add_media("arabic.ttf", "font/ttf", slot_font(ARABIC, 930, &[0x0627], false)).unwrap();
    source.embedded_fonts.push(EmbeddedFont { typeface: ARABIC.into(), regular: Some(id), ..Default::default() });
    let mut destination = source.clone();
    destination.embedded_fonts.clear();
    destination.media.clear();
    for p in [&mut source, &mut destination] {
        let master = Arc::make_mut(&mut p.masters[0]);
        master.shapes.clear();
        master.layouts[0].shapes.clear();
        master.theme.fonts.minor.cs.clear();
        master.theme.fonts.minor.scripts = vec![deckcraft_model::theme::ScriptFont { script: "Arab".into(), typeface: ARABIC.into() }];
        Arc::make_mut(&mut p.slides[0]).shapes.clear();
    }
    let mut body = TextBody::from_text("اا");
    body.body.autofit = Some(AutoFit::None);
    body.paragraphs[0].props.bullet = Some(Bullet::None);
    body.paragraphs[0].runs[0].props.size = Some(40.0);
    Arc::make_mut(&mut source.slides[0]).shapes.push(Shape {
        id: ShapeId(100),
        xfrm: Some(Xfrm::new(20.0, 20.0, 400.0, 70.0)),
        text: Some(body),
        text_box: true,
        ..Default::default()
    });
    let mut s = Session::new();
    s.add_document(DocState::new(source, None, "Source".into()));
    s.execute("edit.select", &json!({"ids": [100]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.add_document(DocState::new(destination, None, "Destination".into()));
    s.execute("edit.paste", &json!({})).unwrap();
    let placed = deckcraft_render::place_slide(&s.doc().unwrap().doc, 0);
    let line = &placed.texts[0].layout.lines[0];
    assert!((line.extent.1 - line.extent.0 - 74.4).abs() < 0.01, "script family must survive a source-only font transfer");
}

#[test]
fn rich_text_paste_does_not_import_replaced_paragraph_defaults() {
    let mut s = Session::new();
    let source = open(&mut s, "source.pptx", &deck(Some(700)));
    let mut destination_doc = (*s.doc().unwrap().doc).clone();
    destination_doc.embedded_fonts.clear();
    s.add_document(DocState::new(destination_doc, None, "Destination".into()));
    let destination = s.active_index().unwrap();
    for (index, family) in [(source, FAMILY), (destination, "Unembedded destination defaults")] {
        s.set_active(index);
        s.edit(|doc, _| {
            for master in &mut doc.masters {
                let master = Arc::make_mut(master);
                for set in [&mut master.theme.fonts.major, &mut master.theme.fonts.minor] {
                    set.latin = "Unembedded theme".into();
                    set.ea.clear();
                    set.cs.clear();
                }
            }
            let para = &mut Arc::make_mut(&mut doc.slides[0]).shapes[0].text.as_mut().unwrap().paragraphs[0];
            para.def_props.font = Some(family.into());
            para.runs[0].props.font = None;
            para.runs[0].props.font_ea = None;
            para.runs[0].props.font_cs = None;
            para.runs[0].props.font_sym = None;
            Ok(())
        })
        .unwrap();
    }
    s.set_active(source);
    s.execute("text.edit", &json!({"id": 100})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.set_active(destination);
    s.execute("text.edit", &json!({"id": 100})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.font_aliases.is_empty(), "discarded source paragraph defaults must not import a font");
    assert!(s.doc().unwrap().doc.embedded_fonts.is_empty());
}

#[test]
fn failed_rich_text_font_import_rolls_back_content_and_preserves_history() {
    let mut s = Session::new();
    open(&mut s, "source.pptx", &deck(Some(700)));
    s.execute("text.edit", &json!({"id": 100})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // The text edit can succeed, but importing the font then needs to remap a colliding
    // media id. Exhausted ids make that second edit fail through the real command path.
    let mut collision = s.clipboard.source_font_media[0].clone();
    collision.data = Arc::new(vec![0]);
    let mut p = Presentation::default();
    p.media.push(collision);
    p.next_id = u32::MAX;
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.shapes.clear();
    slide.shapes.push(Shape {
        id: ShapeId(200),
        text: Some(TextBody::from_text("B")),
        xfrm: Some(Xfrm::new(20.0, 20.0, 200.0, 70.0)),
        text_box: true,
        ..Default::default()
    });
    s.add_document(DocState::new(p, None, "Exhausted destination".into()));
    s.execute("text.edit", &json!({"id": 200})).unwrap();
    s.execute("text.insert", &json!({"text": "!"})).unwrap();
    s.execute("text.selectAll", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    assert!(s.execute("edit.paste", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().doc.as_ref(), before.as_ref(), "failed font import must roll back the already inserted rich text");
    assert_eq!(s.doc().unwrap().selection, selection);
    assert!(s.doc().unwrap().doc.embedded_fonts.is_empty());
    assert!(s.doc().unwrap().doc.font_aliases.is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(
        s.doc().unwrap().shape(ShapeId(200)).unwrap().text.as_ref().unwrap().text(),
        "B",
        "failed paste must not obscure the preceding undo step"
    );
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().shape(ShapeId(200)).unwrap().text.as_ref().unwrap().text(), "B!");
    assert!(s.doc().unwrap().doc.embedded_fonts.is_empty());
    assert!(s.doc().unwrap().doc.font_aliases.is_empty());
}
