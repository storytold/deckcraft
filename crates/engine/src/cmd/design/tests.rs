use std::sync::Arc;

use deckcraft_color::SchemeSlot;
use deckcraft_model::style::PictureMode;
use deckcraft_model::text::Action;
use deckcraft_model::theme::{FontScheme, ScriptFont, builtin_color_schemes, builtin_font_schemes};
use deckcraft_model::{Background, Fill, MediaId, Shape, ShapeKind};
use serde_json::{Value, json};

use crate::{Session, UiRequest};

fn scheme(s: &Session) -> deckcraft_color::ColorScheme {
    s.doc().unwrap().doc.masters[0].theme.colors.clone()
}

fn font_scheme(s: &Session) -> FontScheme {
    s.doc().unwrap().doc.masters[0].theme.fonts.clone()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn png() -> String {
    let mut img = image::RgbaImage::new(2, 2);
    img.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    crate::cmd::base64_encode(&bytes)
}

fn picture(s: &Session) -> deckcraft_model::style::PictureFill {
    match &s.doc().unwrap().doc.slides[0].background {
        Some(Background::Fill { fill: Fill::Picture(pf) }) => pf.clone(),
        other => panic!("expected a picture background, got {other:?}"),
    }
}

#[test]
fn layout_commands_reject_invalid_index() {
    let mut s = Session::with_new();
    s.execute("master.insertLayout", &json!({})).unwrap();
    let count = |s: &Session| s.doc().unwrap().doc.masters.iter().map(|m| m.layouts.len()).sum::<usize>();
    let names = |s: &Session| s.doc().unwrap().doc.masters.iter().flat_map(|m| m.layouts.iter().map(|l| l.name.clone())).collect::<Vec<_>>();
    let n = count(&s);
    let before = names(&s);
    for bad in [json!(-1), json!(1.5)] {
        assert!(s.execute("master.deleteLayout", &json!({"layout": bad})).is_err());
        assert!(s.execute("master.deleteLayout", &json!({"master": bad})).is_err());
        assert!(s.execute("master.renameLayout", &json!({"layout": bad, "name": "x"})).is_err());
        assert_eq!(count(&s), n);
        assert_eq!(names(&s), before);
    }
    s.execute("master.deleteLayout", &json!({})).unwrap();
    assert_eq!(count(&s), n - 1);
}

fn reopen_master_fixture(s: &mut Session) {
    let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).unwrap();
    s.execute("file.openBytes", &json!({"name": "master-copy.pptx", "data": saved["data"]})).unwrap();
}

fn picture_media<'a>(shapes: &'a [Shape], name: &str) -> (&'a Shape, MediaId) {
    let shape = shapes.iter().find(|sh| sh.name == name).unwrap();
    let ShapeKind::Picture { fill } = &shape.kind else { panic!("expected {name} to be a picture") };
    (shape, fill.media)
}

fn assert_master_copy_round_trip(s: &Session, pixels: &[u8], action: &Action, image_url: &str) {
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.masters.len(), 2, "the unused copy is saved");
    let original = doc.masters.iter().find(|m| m.name == "Training").unwrap();
    let copy = doc.masters.iter().find(|m| m.name == "Training Copy").unwrap();
    assert!(copy.preserve);
    assert!(doc.slides.iter().all(|slide| original.layout(slide.layout).is_some()));
    assert!(doc.slides.iter().all(|slide| copy.layout(slide.layout).is_none()));
    let (original_logo, _) = picture_media(&original.shapes, "Fixture logo");
    let (copy_logo, logo_media) = picture_media(&copy.shapes, "Fixture logo");
    assert_eq!(original_logo.xfrm.unwrap().x, 36.0);
    assert_eq!(copy_logo.xfrm.unwrap().x, 140.0);
    assert_eq!(doc.media(logo_media).unwrap().data.as_slice(), pixels);
    let (linked, media) = picture_media(&copy.layouts[0].shapes, "Fixture linked picture");
    assert_eq!(&linked.click.as_ref().unwrap().action, action);
    assert_eq!(doc.media(media).unwrap().link.as_deref(), Some(image_url));
}

#[test]
fn duplicate_slide_master_keeps_the_original_links_and_round_trips_the_unused_copy() {
    use deckcraft_geom::Xfrm;
    use deckcraft_model::style::PictureFill;
    use deckcraft_model::text::Hyperlink;
    use deckcraft_model::{Master, MediaItem, ShapeId};
    use std::collections::HashSet;

    let mut s = Session::with_new();
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "Second slide"})).unwrap();
    let image_url = "https://example.invalid/layout.png";
    let action = Action::Url { url: "https://example.invalid/notes".into() };
    let pixels = crate::cmd::base64_decode(&png()).unwrap();
    s.edit(|doc, _| {
        let embedded = doc.add_media("logo.png", "image/png", pixels.clone()).unwrap();
        let external = MediaId(doc.alloc_id().unwrap());
        doc.media.push(MediaItem {
            id: external,
            name: "layout.png".into(),
            content_type: "image/png".into(),
            data: Arc::new(Vec::new()),
            link: Some(image_url.into()),
        });
        let mut picture = |name: &str, media| Shape {
            id: ShapeId(doc.alloc_id().unwrap()),
            name: name.into(),
            xfrm: Some(Xfrm::new(36.0, 40.0, 80.0, 70.0)),
            kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
            ..Default::default()
        };
        let logo = picture("Fixture logo", embedded);
        let mut linked = picture("Fixture linked picture", external);
        linked.click = Some(Hyperlink {
            action: action.clone(),
            tooltip: String::new(),
            highlight_click: false,
            sound: None,
            stop_sound: false,
            zoom_return: None,
        });
        let master = Arc::make_mut(&mut doc.masters[0]);
        master.name = "Training".into();
        master.shapes.push(logo);
        master.layouts[0].shapes.push(linked);
        Ok(())
    })
    .unwrap();
    // Start from imported media and relationships, the same model a user duplicates.
    reopen_master_fixture(&mut s);

    let spec = crate::find_command("master.duplicate").unwrap();
    assert!(crate::cmd::param_keys(spec.params).unwrap().is_empty());

    let duplicate = json!({});
    let before = Arc::clone(&s.doc().unwrap().doc);
    assert!(s.execute("master.duplicate", &duplicate).is_err());
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc));
    s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
    let n = undo_len(&s);
    let result = s.execute("master.duplicate", &duplicate).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let st = s.doc().unwrap();
    let (original, copy) = (&st.doc.masters[0], &st.doc.masters[1]);
    assert_eq!(st.selection.target, crate::Target::Master { master: 1 });
    assert_eq!(result, json!({"id": copy.id, "name": "Training Copy", "master": 1}));
    assert_eq!(copy.name, "Training Copy");
    assert!(copy.preserve);
    assert_ne!(copy.id, original.id);
    assert_eq!(st.doc.slides, before.slides);
    assert_eq!(original, &before.masters[0]);
    assert_eq!(copy.layouts.len(), original.layouts.len());
    for (new, old) in copy.layouts.iter().zip(&original.layouts) {
        assert_ne!(new.id, old.id);
        assert_eq!(new.name, old.name);
    }
    let shape_ids = |master: &Master| {
        let mut ids = HashSet::new();
        for shapes in std::iter::once(master.shapes.as_slice()).chain(master.layouts.iter().map(|l| l.shapes.as_slice())) {
            deckcraft_model::walk(shapes, &mut |shape, _| assert!(ids.insert(shape.id)));
        }
        ids
    };
    let old_ids = shape_ids(original);
    let new_ids = shape_ids(copy);
    assert_eq!(old_ids.len(), new_ids.len());
    assert!(old_ids.is_disjoint(&new_ids));

    let (source_logo, source_media) = picture_media(&original.shapes, "Fixture logo");
    let (copy_logo, copy_media) = picture_media(&copy.shapes, "Fixture logo");
    assert_eq!(copy_media, source_media, "embedded bytes can be shared");
    assert_eq!(copy_logo.xfrm, source_logo.xfrm);
    let copy_shape = copy_logo.id;
    let (_, source_link) = picture_media(&original.layouts[0].shapes, "Fixture linked picture");
    let (copy_link_shape, copy_link) = picture_media(&copy.layouts[0].shapes, "Fixture linked picture");
    assert_ne!(copy_link, source_link, "the linked picture has its own media item");
    assert_eq!(st.doc.media(copy_link).unwrap().link.as_deref(), Some(image_url));
    assert_eq!(copy_link_shape.click.as_ref().unwrap().action, action);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection.target, crate::Target::Master { master: 0 });
    assert_eq!(undo_len(&s), n);
    s.execute("edit.redo", &json!({})).unwrap();
    s.select(|_, sel| sel.shapes = vec![copy_shape]).unwrap();
    s.execute("shape.setBounds", &json!({"x": 140, "y": 40, "w": 80, "h": 70})).unwrap();

    reopen_master_fixture(&mut s);
    assert_master_copy_round_trip(&s, &pixels, &action, image_url);
}

#[test]
fn civil_dates() {
    assert_eq!(super::civil(0), (1970, 1, 1));
    assert_eq!(super::civil(20_734), (2026, 10, 8));
    // Past `NaiveDate`'s range the 400-year cycles carry the year, exactly, up to the extremes.
    assert_eq!(super::civil(95_026_602), (262_144, 1, 1));
    assert_eq!(super::civil(-96_465_964), (-262_145, 3, 1));
    assert_eq!(super::civil(i64::MAX), (25_252_734_927_768_524, 7, 27));
    assert_eq!(super::civil(i64::MIN), (-25_252_734_927_764_585, 6, 7));
}

#[test]
fn colors_dialog_apply_and_reject() {
    let mut s = Session::with_new();
    let original = scheme(&s);
    let n = undo_len(&s);
    s.execute("design.colors", &json!({})).unwrap();
    s.execute("design.colors", &Value::Null).unwrap();
    assert_eq!(scheme(&s), original);
    assert_eq!(undo_len(&s), n, "opening the dialog does not edit");
    assert_eq!(s.ui_requests.len(), 2);
    match &s.ui_requests[0] {
        UiRequest::Dialog { id, params } => {
            assert_eq!(id, "themeColors");
            assert_eq!(params["name"], "DeckCraft");
            let colors = params["colors"].as_object().unwrap();
            assert_eq!(colors.len(), 12);
            assert_eq!(colors["accent1"].as_str().unwrap(), format!("#{}", original.get(SchemeSlot::Accent1).hex()));
            assert!(colors.contains_key("folHlink"));
        }
        other => panic!("expected a dialog, got {other:?}"),
    }

    s.execute("design.colors", &json!({"name": "Harbor"})).unwrap();
    let harbor = builtin_color_schemes().into_iter().find(|c| c.name == "Harbor").unwrap();
    assert_eq!(scheme(&s).name, "Harbor");
    assert_eq!(scheme(&s).get(SchemeSlot::Accent1), harbor.get(SchemeSlot::Accent1));
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Colors");
    s.execute("design.colors", &json!({"name": "Harbor"})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "the same scheme is not an undo step");
    colors_dialog_rejects(&mut s, n, &harbor);
}

fn colors_dialog_rejects(s: &mut Session, n: usize, harbor: &deckcraft_color::ColorScheme) {
    let err = s.execute("design.colors", &json!({"name": "Nope"})).unwrap_err().to_string();
    assert!(err.contains("no colour scheme `Nope`"), "{err}");
    assert!(s.execute("design.colors", &json!({"name": "  "})).is_err());
    assert!(s.execute("design.colors", &json!({"name": 1})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {}})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": "red"})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {"bg1": "#112233"}})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {"tx1": "#112233"}})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {"phClr": "#112233"}})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {"nope": "#112233"}})).is_err());
    assert!(s.execute("design.colors", &json!({"colors": {"accent1": "zz"}})).is_err());
    assert!(s.execute("design.colors", &json!({"name": "Harbor", "colors": {}})).is_err());
    assert_eq!(scheme(s).name, "Harbor");
    assert_eq!(scheme(s).get(SchemeSlot::Accent1), harbor.get(SchemeSlot::Accent1));
    assert_eq!(undo_len(s), n + 1);
    colors_dialog_custom_overrides(s, n, harbor);
}

fn colors_dialog_custom_overrides(s: &mut Session, n: usize, harbor: &deckcraft_color::ColorScheme) {
    s.execute("design.colors", &json!({"colors": {"accent1": "112233"}})).unwrap();
    assert_eq!(scheme(s).name, "Custom");
    assert_eq!(scheme(s).get(SchemeSlot::Accent1).hex(), "112233");
    assert_eq!(scheme(s).get(SchemeSlot::Accent2), harbor.get(SchemeSlot::Accent2));
    assert_eq!(undo_len(s), n + 2);

    let meadow = builtin_color_schemes().into_iter().find(|c| c.name == "Meadow").unwrap();
    s.execute("design.colors", &json!({"name": "Meadow", "colors": {"lt1": "#010203"}})).unwrap();
    assert_eq!(scheme(s).name, "Meadow");
    assert_eq!(scheme(s).get(SchemeSlot::Lt1).hex(), "010203");
    assert_eq!(scheme(s).get(SchemeSlot::Accent1), meadow.get(SchemeSlot::Accent1));
    assert_eq!(undo_len(s), n + 3);

    s.execute("design.colors", &json!({"name": "Talk", "colors": {"dk1": "#ABCDEF"}})).unwrap();
    assert_eq!(scheme(s).name, "Talk");
    assert_eq!(scheme(s).get(SchemeSlot::Dk1).hex(), "ABCDEF");
    assert_eq!(scheme(s).get(SchemeSlot::Lt1).hex(), "010203");
    assert_eq!(scheme(s).get(SchemeSlot::Accent1), meadow.get(SchemeSlot::Accent1));

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(scheme(s).name, "Meadow");
    assert_eq!(scheme(s).get(SchemeSlot::Dk1), meadow.get(SchemeSlot::Dk1));
}

#[test]
fn fonts_dialog_apply_and_reject() {
    let mut s = Session::with_new();
    let original = font_scheme(&s);
    let n = undo_len(&s);
    s.execute("design.fonts", &json!({})).unwrap();
    s.execute("design.fonts", &Value::Null).unwrap();
    s.execute("design.fonts", &json!([1, 2])).unwrap();
    assert_eq!(font_scheme(&s), original);
    assert_eq!(undo_len(&s), n, "opening the dialog does not edit");
    assert_eq!(s.ui_requests.len(), 3);
    match &s.ui_requests[0] {
        UiRequest::Dialog { id, params } => {
            assert_eq!(id, "themeFonts");
            assert_eq!(params["name"], original.name);
            assert_eq!(params["major"], original.major.latin);
            assert_eq!(params["minor"], original.minor.latin);
        }
        other => panic!("expected a dialog, got {other:?}"),
    }

    s.execute("design.fonts", &json!({"name": "classic"})).unwrap();
    let classic = builtin_font_schemes().into_iter().find(|f| f.name == "Classic").unwrap();
    assert_eq!(font_scheme(&s), classic, "a builtin name keeps that scheme, including its own name");
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Fonts");
    s.execute("design.fonts", &json!({"name": "Classic"})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "the same scheme is not an undo step");

    let err = s.execute("design.fonts", &json!({"name": "Nope"})).unwrap_err().to_string();
    assert!(err.contains("no font scheme `Nope`"), "{err}");
    assert!(s.execute("design.fonts", &json!({"name": "  "})).is_err());
    assert!(s.execute("design.fonts", &json!({"name": 1})).is_err());
    assert!(s.execute("design.fonts", &json!({"major": ""})).is_err());
    assert!(s.execute("design.fonts", &json!({"major": "  "})).is_err());
    assert!(s.execute("design.fonts", &json!({"minor": 1})).is_err());
    assert!(s.execute("design.fonts", &json!({"name": "Classic", "major": ""})).is_err());
    assert_eq!(font_scheme(&s), classic);
    assert_eq!(undo_len(&s), n + 1);
    fonts_dialog_custom_overrides(&mut s);
}

fn fonts_dialog_custom_overrides(s: &mut Session) {
    s.edit(|doc, _| {
        let fonts = &mut std::sync::Arc::make_mut(&mut doc.masters[0]).theme.fonts;
        fonts.major.ea = "EA Major".into();
        fonts.minor.cs = "CS Minor".into();
        fonts.major.scripts.push(ScriptFont { script: "Arab".into(), typeface: "Noto Naskh Arabic".into() });
        Ok(())
    })
    .unwrap();
    let marked = font_scheme(s);
    let n = undo_len(s);

    s.execute("design.fonts", &json!({"major": " Lato "})).unwrap();
    let custom = font_scheme(s);
    assert_eq!(custom.name, "Custom");
    assert_eq!(custom.major.latin, "Lato");
    assert_eq!(custom.minor.latin, "Lato", "an omitted minor copies major");
    assert_eq!(custom.major.ea, "EA Major");
    assert_eq!(custom.minor.cs, "CS Minor");
    assert_eq!(custom.major.scripts, marked.major.scripts);
    assert_eq!(undo_len(s), n + 1);

    s.execute("design.fonts", &json!({"minor": "Roboto"})).unwrap();
    assert_eq!(font_scheme(s).name, "Custom");
    assert_eq!(font_scheme(s).major.latin, "Lato");
    assert_eq!(font_scheme(s).minor.latin, "Roboto");
    assert_eq!(font_scheme(s).major.ea, "EA Major");
    assert_eq!(undo_len(s), n + 2);

    s.execute("design.fonts", &json!({"name": "Classic", "major": "Inter"})).unwrap();
    assert_eq!(font_scheme(s).name, "Classic");
    assert_eq!(font_scheme(s).major.latin, "Inter");
    assert_eq!(font_scheme(s).minor.latin, "Open Sans");
    assert_eq!(font_scheme(s).major.ea, "");
    assert!(font_scheme(s).major.scripts.is_empty(), "a builtin is applied before the latin overlay");
    assert_eq!(undo_len(s), n + 3);

    s.edit(|doc, _| {
        std::sync::Arc::make_mut(&mut doc.masters[0]).theme.fonts.major.ea = "Kept".into();
        Ok(())
    })
    .unwrap();
    s.execute("design.fonts", &json!({"name": "Talk", "minor": "Nunito Sans"})).unwrap();
    assert_eq!(font_scheme(s).name, "Talk");
    assert_eq!(font_scheme(s).major.latin, "Inter");
    assert_eq!(font_scheme(s).minor.latin, "Nunito Sans");
    assert_eq!(font_scheme(s).major.ea, "Kept");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Fonts");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(font_scheme(s).name, "Classic");
    assert_eq!(font_scheme(s).major.ea, "Kept");
    assert_eq!(font_scheme(s).minor.latin, "Open Sans");
}

#[test]
fn background_picture_options_tile_transparency_and_copy() {
    let mut s = Session::with_new();
    let n = undo_len(&s);
    let err = s.execute("design.background", &json!({"pictureProps": {"tile": true}})).unwrap_err().to_string();
    assert!(err.contains("picture background"), "{err}");
    assert!(s.execute("design.background", &json!({"transparency": 0.2})).is_err());
    assert_eq!(undo_len(&s), n);

    s.execute("design.background", &json!({"color": "accent1", "transparency": 0.25})).unwrap();
    match &s.doc().unwrap().doc.slides[0].background {
        Some(Background::Fill { fill: Fill::Solid { color } }) => assert!((color.alpha() - 0.75).abs() < 1e-4, "{}", color.alpha()),
        other => panic!("expected a solid background, got {other:?}"),
    }
    let n = undo_len(&s);
    s.execute("design.background", &json!({"transparency": 0.25})).unwrap();
    assert_eq!(undo_len(&s), n, "the same transparency is not an undo step");

    s.execute("design.background", &json!({"picture": png(), "name": "dot.png", "transparency": 0.4, "pictureProps": {"tile": true}})).unwrap();
    let pf = picture(&s);
    assert!((pf.alpha.unwrap_or(1.0) - 0.6).abs() < 1e-6);
    assert!(matches!(pf.mode, PictureMode::Tile { .. }));
    let n = undo_len(&s);

    s.execute(
        "design.background",
        &json!({"pictureProps": {"offsetX": 12.0, "offsetY": -3.0, "scaleX": 0.5, "scaleY": 50.0, "align": "ctr", "mirror": "xy", "rotateWithShape": false}}),
    )
    .unwrap();
    match picture(&s).mode {
        PictureMode::Tile { tx, ty, sx, sy, flip, align } => {
            assert_eq!((tx, ty, sx, sy), (12.0, -3.0, 0.5, 10.0));
            assert_eq!(flip, "xy");
            assert_eq!(align, "ctr");
        }
        other => panic!("expected a tile, got {other:?}"),
    }
    assert!(picture(&s).upright);
    s.execute("design.background", &json!({"pictureProps": {"align": "bogus", "offsetX": "nope"}})).unwrap();
    match picture(&s).mode {
        PictureMode::Tile { tx, align, .. } => {
            assert_eq!(tx, 12.0);
            assert_eq!(align, "ctr");
        }
        other => panic!("expected the tile to stay, got {other:?}"),
    }
    assert_eq!(undo_len(&s), n + 1, "ignored options are not an undo step");

    s.execute("design.background", &json!({"pictureProps": {"tile": false, "stretch": [0.1, 0.2, 0.0, 0.0]}})).unwrap();
    match picture(&s).mode {
        PictureMode::Stretch { fill_rect } => assert_eq!(fill_rect, [0.1, 0.2, 0.0, 0.0]),
        other => panic!("expected a stretch, got {other:?}"),
    }

    s.execute("slide.new", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.slides[1].background.is_none());
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    let n = undo_len(&s);
    s.execute("design.background", &json!({"copy": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.slides[1].background, s.doc().unwrap().doc.slides[0].background);
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Format Background");
    s.execute("design.background", &json!({"copy": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "copying an already shared background is not an undo step");
}

#[test]
fn background_all_applies_to_master_and_new_slides_inherit() {
    let mut s = Session::with_new();
    s.execute("file.new", &json!({"theme": "Nocturne"})).unwrap();
    let s0 = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
    assert_eq!(s0["background"], "#121826");

    let n = undo_len(&s);
    s.execute("design.background", &json!({"color": "#0D0D0D", "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1);

    // Idempotency: re-applying the same background to all is a no-op (no extra undo step)
    s.execute("design.background", &json!({"color": "#0D0D0D", "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "re-applying already applied background is not an undo step");

    // Slide 0 has new background, master has new background, layouts cleared
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.slides[0].background, Some(Background::Fill { .. })));
    assert_eq!(doc.masters[0].background, doc.slides[0].background);
    for l in &doc.masters[0].layouts {
        assert!(l.background.is_none());
    }

    // Newly added slides inherit the master background (fixes #891)
    s.execute("slide.new", &json!({"layout": "titleAndContent", "title": "new"})).unwrap();
    let s0_after = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
    let s1_after = s.execute("slide.inspect", &json!({"index": 1})).unwrap();
    assert_eq!(s0_after["background"], "#0D0D0D");
    assert_eq!(s1_after["background"], "#0D0D0D");

    // Undo restores previous slide and master backgrounds
    s.execute("edit.undo", &json!({})).unwrap(); // undos slide.new
    assert_eq!(s.doc().unwrap().doc.slides.len(), 1);
    s.execute("edit.undo", &json!({})).unwrap(); // undos design.background
    let s0_reverted = s.execute("slide.inspect", &json!({"index": 0})).unwrap();
    assert_eq!(s0_reverted["background"], "#121826");
}

#[test]
fn background_copy_from_slide_following_master_preserves_master_and_layout_backgrounds() {
    let mut s = Session::with_new();
    s.execute("file.new", &json!({"theme": "Nocturne"})).unwrap();
    s.execute("slide.new", &json!({"layout": "titleAndContent"})).unwrap();

    let custom_layout_bg = Background::Fill { fill: Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(0x22, 0x22, 0x22))) };
    s.edit(|doc, _| {
        let m = Arc::make_mut(&mut doc.masters[0]);
        m.layouts[0].background = Some(custom_layout_bg.clone());
        Ok(())
    })
    .unwrap();

    // Slide 0 follows master (background: None)
    assert!(s.doc().unwrap().doc.slides[0].background.is_none());
    // Give Slide 1 an explicit override
    s.execute("design.background", &json!({"color": "#FF0000", "index": 1})).unwrap();
    assert!(s.doc().unwrap().doc.slides[1].background.is_some());

    let orig_master_bg = s.doc().unwrap().doc.masters[0].background.clone();
    assert!(orig_master_bg.is_some());

    // Select slide 0 (which follows master) and apply copy to all
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    let n = undo_len(&s);
    s.execute("design.background", &json!({"copy": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1);

    // Slide 1 has been reset to None (follows master), slide 0 remains None
    let doc = &s.doc().unwrap().doc;
    assert!(doc.slides[0].background.is_none());
    assert!(doc.slides[1].background.is_none());

    // Master and layout backgrounds survived!
    assert_eq!(doc.masters[0].background, orig_master_bg);
    assert_eq!(doc.masters[0].layouts[0].background, Some(custom_layout_bg));

    // Idempotency: re-applying copy is a no-op
    s.execute("design.background", &json!({"copy": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "re-copying when already matching is a no-op");
}

#[test]
fn background_reset_all_preserves_master_and_layout_backgrounds() {
    let mut s = Session::with_new();
    s.execute("file.new", &json!({"theme": "Nocturne"})).unwrap();
    s.execute("slide.new", &json!({"layout": "titleAndContent"})).unwrap();

    let custom_layout_bg = Background::Fill { fill: Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(0x33, 0x33, 0x33))) };
    s.edit(|doc, _| {
        let m = Arc::make_mut(&mut doc.masters[0]);
        m.layouts[0].background = Some(custom_layout_bg.clone());
        Ok(())
    })
    .unwrap();

    let orig_master_bg = s.doc().unwrap().doc.masters[0].background.clone();
    assert!(orig_master_bg.is_some());

    // Set explicit backgrounds on both slides individually (master remains untouched)
    s.execute("design.background", &json!({"color": "#0D0D0D", "index": 0})).unwrap();
    s.execute("design.background", &json!({"color": "#0D0D0D", "index": 1})).unwrap();
    assert!(s.doc().unwrap().doc.slides[0].background.is_some());
    assert!(s.doc().unwrap().doc.slides[1].background.is_some());

    // Now perform reset with all
    let n = undo_len(&s);
    s.execute("design.background", &json!({"reset": true, "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1);

    // Slides reset to None to follow master
    let doc = &s.doc().unwrap().doc;
    assert!(doc.slides[0].background.is_none());
    assert!(doc.slides[1].background.is_none());

    // Master and layout backgrounds survived!
    assert_eq!(doc.masters[0].background, orig_master_bg);
    assert_eq!(doc.masters[0].layouts[0].background, Some(custom_layout_bg));

    // Idempotency: re-running reset all is a no-op
    s.execute("design.background", &json!({"reset": true, "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "re-resetting when already reset is a no-op");
}

#[test]
fn background_all_only_touches_used_masters() {
    let mut s = Session::with_new();
    s.execute("file.new", &json!({"theme": "Nocturne"})).unwrap();

    // Add a second master to presentation
    let second_master_bg = Background::Fill { fill: Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(0x55, 0x55, 0x55))) };
    s.edit(|doc, _| {
        let mut m2 = (*doc.masters[0]).clone();
        m2.id = deckcraft_model::MasterId(999);
        m2.background = Some(second_master_bg.clone());
        doc.masters.push(Arc::new(m2));
        Ok(())
    })
    .unwrap();

    assert_eq!(s.doc().unwrap().doc.masters.len(), 2);
    // Slides only use master 0 (default layout)
    s.execute("design.background", &json!({"color": "#AA0000", "all": true})).unwrap();

    let doc = &s.doc().unwrap().doc;
    // Master 0 updated
    assert_eq!(doc.masters[0].background, doc.slides[0].background);
    // Master 1 preserved!
    assert_eq!(doc.masters[1].background, Some(second_master_bg));
}

#[test]
fn background_all_clears_layout_overrides_even_if_slides_and_master_match() {
    let mut s = Session::with_new();
    s.execute("file.new", &json!({"theme": "Nocturne"})).unwrap();

    // Set all slides and master to #AA0000
    s.execute("design.background", &json!({"color": "#AA0000", "all": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.masters[0].background, s.doc().unwrap().doc.slides[0].background);

    // Add a layout override on layout 0
    let custom_bg = Background::Fill { fill: Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_color::Rgba::rgb(0x12, 0x34, 0x56))) };
    s.edit(|doc, _| {
        let m = Arc::make_mut(&mut doc.masters[0]);
        m.layouts[0].background = Some(custom_bg);
        Ok(())
    })
    .unwrap();

    // Re-run Apply to All with #AA0000. Must not be skipped as no-op; must clear layout override.
    let n = undo_len(&s);
    s.execute("design.background", &json!({"color": "#AA0000", "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "should execute and clear layout override, not treat as no-op");

    let doc = &s.doc().unwrap().doc;
    assert!(doc.masters[0].layouts[0].background.is_none());

    // Now that layout override is cleared, repeating is an actual no-op
    s.execute("design.background", &json!({"color": "#AA0000", "all": true})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "now it is truly a no-op");
}

#[test]
fn background_rejects_invalid_index() {
    let mut s = Session::with_new();
    s.execute("slide.new", &json!({})).unwrap();
    s.execute("slide.go", &json!({"index": 0})).unwrap();
    let before = s.doc().unwrap().doc.slides[0].background.clone();
    for bad in [json!(-1), json!(1.5)] {
        assert!(s.execute("design.background", &json!({"color": "#0000C8", "index": bad})).is_err());
        assert!(s.execute("design.background", &json!({"transparency": 0.5, "index": bad})).is_err());
        assert_eq!(s.doc().unwrap().doc.slides[0].background, before);
    }
}
