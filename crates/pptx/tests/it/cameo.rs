//! Cameo round trips: the `alf:liveFeedProps` marker and the `asvg:svgBlip` placeholder.
//!
//! The decks are built in code, never produced by PowerPoint: an SVG placeholder we draw and an
//! ordinary PNG for the checked-in-picture case.

use std::io::{Cursor, Read, Write};

use deckcraft_geom::Xfrm;
use deckcraft_model::style::PictureFill;
use deckcraft_model::{Cameo, CameraBackground, CameraBackgroundMode, Geom, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn svg() -> Vec<u8> {
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" rx="8" fill="#33404f"/><circle cx="16" cy="16" r="7" fill="#8fd3ff"/></svg>"##.to_vec()
}

fn png() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 200, 30]));
    let mut out = Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut f = z.by_name(name).expect("part");
    let mut s = String::new();
    f.read_to_string(&mut s).expect("read");
    s
}

fn deck(media: &str, bytes: Vec<u8>) -> Presentation {
    let mut p = defaults::new_presentation(None);
    let m = p.add_media(media, if media.ends_with(".svg") { "image/svg+xml" } else { "image/png" }, bytes).expect("media");
    let shape = Shape {
        id: ShapeId(p.alloc_id().expect("id")),
        name: "Camera 1".into(),
        xfrm: Some(Xfrm::new(700.0, 360.0, 162.0, 162.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media: m, ..Default::default() } },
        geom: Geom::preset("ellipse"),
        cameo: Some(Cameo::live()),
        ..Default::default()
    };
    if let Some(s) = p.slides.first_mut() {
        std::sync::Arc::make_mut(s).shapes.push(shape);
    }
    p
}

#[test]
fn cameo_round_trip_writes_the_live_feed_marker_and_svg_blip() {
    let p = deck("cameo-placeholder.svg", svg());
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(
        xml.contains(
            "<p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/><a:extLst><a:ext uri=\"{51228E76-BA90-4043-B771-695A4F85340A}\"><alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/></a:ext></a:extLst></p:cNvPicPr>"
        ),
        "{xml}"
    );
    let blip = xml.find("<a:blip r:embed=\"rId").expect("a blip with a raster fallback: {xml}");
    let after = &xml[blip..];
    let ext = after.find("<a:extLst>").expect("a blip extension list: {xml}");
    let svg = after.find("<asvg:svgBlip").expect("an svg blip extension: {xml}");
    assert!(svg > ext && svg < after.find("</a:blip>").unwrap_or(usize::MAX), "the svg blip rides in the blip's extLst: {xml}");
    // The placeholder is its own image part, related from the slide.
    assert!(xml.contains("<a:prstGeom prst=\"ellipse\">"), "{xml}");
    assert!(part(&bytes, "ppt/slides/_rels/slide1.xml.rels").contains("image1.svg"));

    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    let sh = found.expect("cameo shape");
    assert!(sh.is_cameo());
    assert_eq!(sh.cameo.as_ref().map(|c| c.live), Some(true));
    assert_eq!(sh.cameo.as_ref().and_then(|c| c.device.as_deref()), None);
    assert_eq!(sh.cameo.as_ref().and_then(|c| c.recorded), None);
    assert_eq!(sh.geom.preset_name(), Some("ellipse"));
    let media = match &sh.kind {
        ShapeKind::Picture { fill } => fill.media,
        _ => panic!("picture"),
    };
    assert_eq!(q.media(media).map(|m| m.content_type.as_str()), Some("image/svg+xml"));
}

#[test]
fn cameo_with_a_raster_placeholder_keeps_the_marker() {
    let p = deck("still.png", png());
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:liveFeedProps"), "{xml}");
    assert!(xml.contains("<a:blip r:embed=\"rId"), "{xml}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    assert!(found.expect("cameo").is_cameo());
}

#[test]
fn an_svg_cameo_keeps_its_blip_adjustments() {
    // A grayscale SVG Cameo must write `a:grayscl` inside the blip (before its `a:extLst`) and
    // read it back, like the raster form does.
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let ShapeKind::Picture { fill } = &mut sh.kind {
                fill.adjust.grayscale = true;
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    let blip = xml.find("<a:blip r:embed=\"rId").expect("an open blip in {xml}");
    let after = &xml[blip..];
    let ext = after.find("<a:extLst>").expect("an extLst in {xml}");
    let gray = after.find("<a:grayscl/>").expect("grayscale in {xml}");
    assert!(gray < ext, "adjustments ride in the blip before its extLst: {xml}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    let grayscale = match &found.expect("cameo").kind {
        ShapeKind::Picture { fill } => fill.adjust.grayscale,
        _ => panic!("picture"),
    };
    assert!(grayscale, "grayscale survives the round trip");
}

#[test]
fn a_linked_svg_cameo_writes_r_link_not_r_embed() {
    // Linked media has no package part: `r:embed` on `asvg:svgBlip` would name a relationship
    // that is not inside the package, so the linked form delegates to the raster blip's `r:link`.
    let mut p = deck("cameo-placeholder.svg", svg());
    let media = p.media.iter_mut().find(|m| m.name == "cameo-placeholder.svg").expect("placeholder");
    media.data = std::sync::Arc::new(vec![]);
    media.link = Some("https://example.org/cameo-placeholder.svg".into());
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("<asvg:svgBlip"), "no SVG blip for linked media: {xml}");
    assert!(xml.contains("<a:blip r:link=\"rId"), "linked media rides r:link: {xml}");
}

#[test]
fn a_camera_background_survives_a_round_trip() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">",
        "<alf:backgroundProps><alf:Blur/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:backgroundProps><alf:Blur/></alf:backgroundProps>"), "{xml}");

    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    let kept = found.expect("cameo").cameo.and_then(|c| c.raw).expect("kept feed");
    assert!(kept.contains("backgroundProps") && kept.contains("Blur"), "{kept}");

    // A second save writes the same settings back.
    let bytes = deckcraft_pptx::export(&q).expect("export");
    assert!(part(&bytes, "ppt/slides/slide1.xml").contains("backgroundProps"));
}

/// A mode chosen in the app (`Cameo.background`, no raw feed yet) is written as
/// `alf:backgroundProps` and read back as the structured mode.
#[test]
fn a_structured_background_mode_round_trips_without_a_raw_feed() {
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = None;
                c.background = Some(CameraBackground::new(CameraBackgroundMode::Blur));
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:backgroundProps><alf:Blur/></alf:backgroundProps>"), "{xml}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    let cameo = found.expect("cameo").cameo.expect("marker");
    assert_eq!(cameo.background.as_ref().map(|b| b.mode), Some(CameraBackgroundMode::Blur), "{cameo:?}");
}

/// Changing the mode after importing a feed rewrites the mode element and keeps unknown children.
#[test]
fn changing_the_mode_rewrites_a_kept_feed_and_keeps_unknown_children() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">",
        "<alf:backgroundProps><alf:Blur/><x:keep xmlns:x=\"urn:unknown\"/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
                c.background = Some(CameraBackground::new(CameraBackgroundMode::Removed));
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:Removed/>"), "{xml}");
    assert!(!xml.contains("<alf:Blur/>"), "the old mode is replaced: {xml}");
    assert!(xml.contains("<x:keep xmlns:x=\"urn:unknown\"/>"), "unknown children survive: {xml}");
}

fn cameo_background_of(bytes: &[u8]) -> Option<CameraBackground> {
    let q = deckcraft_pptx::import(bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    found.expect("cameo").cameo.and_then(|c| c.background)
}

fn with_raw_feed(raw: &str, background: Option<CameraBackground>) -> Presentation {
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
                c.background = background.clone();
            }
        }
    }
    p
}

/// The plain Normal marker is self-closing; selecting Blur afterwards must expand it instead of
/// returning the unchanged marker.
#[test]
fn a_self_closing_feed_gains_the_selected_mode() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:backgroundProps><alf:Blur/></alf:backgroundProps>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Blur), "{xml}");
}

/// A self-closing `backgroundProps` gets the mode too.
#[test]
fn a_self_closing_background_props_gains_the_mode() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundProps/></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:backgroundProps><alf:Removed/></alf:backgroundProps>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Removed));
}

/// Only the direct mode child is replaced; a nested `x:Blur` in unknown extension metadata is kept.
#[test]
fn changing_the_mode_replaces_only_the_direct_mode_child() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">",
        "<alf:backgroundProps><a:extLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:ext uri=\"{1}\"><x:Blur xmlns:x=\"urn:vendor\"/></a:ext></a:extLst><alf:Normal/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<x:Blur xmlns:x=\"urn:vendor\"/>"), "nested metadata survives: {xml}");
    assert!(!xml.contains("<alf:Normal/>"), "the direct mode was replaced: {xml}");
    assert!(xml.contains("<alf:Blur/>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Blur));
}

/// A mode element with children is replaced whole, with its qualified closing tag.
#[test]
fn a_mode_element_with_children_is_replaced_whole() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">",
        "<alf:backgroundProps><alf:Blur><a:extLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"/></alf:Blur></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:Removed/>"), "{xml}");
    assert!(!xml.contains("</alf:Blur>") && !xml.contains("<alf:Blur>"), "the old element is gone: {xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Removed));
}

/// A foreign-namespace mode child is metadata, not the Cameo's background.
#[test]
fn a_foreign_namespace_mode_is_not_read() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" xmlns:x=\"urn:vendor\">",
        "<alf:backgroundProps><x:Blur/><alf:Normal/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let p = with_raw_feed(raw, None);
    let bytes = deckcraft_pptx::export(&p).expect("export");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Normal));
}

/// A feed in the default namespace is expanded without inventing a bogus prefix.
#[test]
fn a_default_namespace_feed_gains_the_selected_mode() {
    let raw = "<liveFeedProps xmlns=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<backgroundProps><Blur/></backgroundProps>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Blur));
}

/// Expanding a self-closing `backgroundProps` keeps its namespace declaration (and other attrs).
#[test]
fn a_self_closing_background_props_keeps_its_namespace() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><bg:backgroundProps xmlns:bg=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("xmlns:bg=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\""), "{xml}");
    assert!(xml.contains("<bg:Removed/>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Removed));
}

/// A mode element carrying attributes is recognized and replaced whole.
#[test]
fn a_mode_element_with_attributes_is_replaced() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundProps><alf:Normal xmlns:x=\"urn:v\"/></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("<alf:Normal"), "the attributed mode is replaced: {xml}");
    assert!(xml.contains("<alf:Blur/>"), "{xml}");
}

/// A direct foreign-namespace mode child is metadata; only the livefeed mode is replaced.
#[test]
fn a_direct_foreign_mode_child_survives() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundProps><x:Blur xmlns:x=\"urn:vendor\"/><alf:Normal/></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<x:Blur xmlns:x=\"urn:vendor\"/>"), "{xml}");
    assert!(!xml.contains("<alf:Normal/>"), "{xml}");
    assert!(xml.contains("<alf:Blur/>"), "{xml}");
}

/// A nested same-name mode element does not terminate the replacement early.
#[test]
fn a_nested_mode_element_is_replaced_without_a_stray_close() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundProps><alf:Blur><alf:Blur/></alf:Blur></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("</alf:Blur>"), "no stray end tag: {xml}");
    assert!(xml.contains("<alf:Removed/>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Removed));
}

/// A direct child that rebinds the feed prefix to a vendor namespace is metadata, not a mode.
#[test]
fn a_rebound_prefix_on_a_direct_child_is_not_a_mode() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundProps><alf:Blur xmlns:alf=\"urn:vendor\"/><alf:Normal/></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:Blur xmlns:alf=\"urn:vendor\"/>"), "vendor child kept: {xml}");
    assert!(!xml.contains("<alf:Normal/>"), "{xml}");
    assert!(xml.contains("<alf:Blur/>"), "{xml}");
}

/// A vendor `backgroundProps` before the real one must not receive the mode.
#[test]
fn a_foreign_background_props_before_the_real_one_is_ignored() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><backgroundProps xmlns=\"urn:vendor\"><Normal/></backgroundProps><alf:backgroundProps><alf:Normal/></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<backgroundProps xmlns=\"urn:vendor\"><Normal/></backgroundProps>"), "vendor element kept: {xml}");
    assert!(!xml.contains("<alf:Normal/>"), "{xml}");
    assert!(xml.contains("<alf:Removed/>"), "{xml}");
    assert_eq!(
        cameo_background_of(&bytes).map(|b| b.mode),
        Some(CameraBackgroundMode::Removed),
        "import reads the genuine element, not the vendor one"
    );
}

/// A direct child whose name merely starts with `backgroundProps` is not the background element.
#[test]
fn a_background_props_extra_child_is_not_selected() {
    let raw = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:backgroundPropsExtra/><alf:backgroundProps><alf:Normal/></alf:backgroundProps></alf:liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Removed)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<alf:backgroundPropsExtra/>"), "the similar child is preserved: {xml}");
    assert!(xml.contains("<alf:backgroundProps><alf:Removed/></alf:backgroundProps>"), "{xml}");
    assert!(!xml.contains("<alf:Normal/>"), "{xml}");
}

/// An open `backgroundProps` in the default namespace gets an unprefixed mode tag, not `<:Blur/>`.
#[test]
fn a_default_namespace_open_background_props_uses_qname() {
    let raw = "<liveFeedProps xmlns=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><backgroundProps><Normal/></backgroundProps></liveFeedProps>";
    let p = with_raw_feed(raw, Some(CameraBackground::new(CameraBackgroundMode::Blur)));
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("<:"), "well-formed generated name: {xml}");
    assert!(xml.contains("<Blur/>"), "{xml}");
    assert_eq!(cameo_background_of(&bytes).map(|b| b.mode), Some(CameraBackgroundMode::Blur));
}

#[test]
fn an_ordinary_svg_picture_is_not_a_cameo() {
    let mut p = deck("plain.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        let slide = std::sync::Arc::make_mut(s);
        for sh in &mut slide.shapes {
            sh.cameo = None;
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("liveFeedProps"), "{xml}");
    assert!(xml.contains("<a:blip r:embed=\"rId"), "{xml}");
}

/// An unrelated extension whose child is merely *named* `liveFeedProps` must not turn an ordinary
/// picture into a Cameo: the marker is the livefeed URI under `p:cNvPicPr/a:extLst`.
#[test]
fn an_unrelated_extension_named_live_feed_props_is_not_a_cameo() {
    let mut p = deck("plain.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            sh.cameo = None;
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..src.len() {
        let mut f = src.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).expect("read");
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(data).expect("utf8");
            let close = xml.find("</p:cNvPicPr>").expect("picture properties");
            let unrelated =
                "<a:extLst><a:ext uri=\"{00000000-0000-0000-0000-000000000000}\"><x:liveFeedProps xmlns:x=\"urn:vendor\"/></a:ext></a:extLst>";
            data = format!("{}{}{}", &xml[..close], unrelated, &xml[close..]).into_bytes();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).expect("start");
        out.write_all(&data).expect("write");
    }
    let doctored = out.finish().expect("finish").into_inner();
    let q = deckcraft_pptx::import(&doctored).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    assert!(found.expect("picture").cameo.is_none(), "an unrelated extension is not the Cameo marker");
}

/// Some generators declare the feed's `alf` prefix on the enclosing `a:ext` instead of the feed
/// element. The kept feed must carry that declaration, or the exported slide holds an unbound
/// prefix and PowerPoint offers to repair it.
#[test]
fn a_feed_whose_prefix_is_bound_on_the_wrapper_exports_bound() {
    let bytes = deckcraft_pptx::export(&deck("cameo-placeholder.svg", svg())).expect("export");
    let mut src = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..src.len() {
        let mut f = src.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).expect("read");
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(data).expect("utf8");
            let moved = xml.replacen(
                "<a:ext uri=\"{51228E76-BA90-4043-B771-695A4F85340A}\"><alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>",
                "<a:ext uri=\"{51228E76-BA90-4043-B771-695A4F85340A}\" xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"><alf:liveFeedProps/>",
                1,
            );
            assert_ne!(moved, xml, "the exported feed is rewritten onto the wrapper");
            data = moved.into_bytes();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).expect("start");
        out.write_all(&data).expect("write");
    }
    let bytes = out.finish().expect("finish").into_inner();

    let q = deckcraft_pptx::import(&bytes).expect("import");
    let mut found = None;
    deckcraft_model::walk(&q.slides[0].shapes, &mut |sh, _| {
        if sh.name == "Camera 1" {
            found = Some(sh.clone());
        }
    });
    let kept = found.expect("cameo").cameo.and_then(|c| c.raw).expect("kept feed");
    assert!(kept.contains("xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\""), "{kept}");

    let bytes = deckcraft_pptx::export(&q).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(
        xml.contains(
            "<a:ext uri=\"{51228E76-BA90-4043-B771-695A4F85340A}\"><alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/></a:ext>"
        ),
        "{xml}"
    );
    assert!(!xml.contains("<alf:liveFeedProps/>"), "no unbound prefix: {xml}");
}

/// A relationship-free extension child (unknown metadata inside `a:extLst`) is kept rather than
/// rejecting the whole feed: the exporter resolves namespaces and only rejects relationship refs.
#[test]
fn a_relationship_free_extension_child_survives_export() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:x=\"urn:custom-metadata\">",
        "<alf:backgroundProps><a:extLst><a:ext uri=\"{11111111-2222-3333-4444-555555555555}\"><x:meta x:kind=\"camera\"/></a:ext></a:extLst></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<a:extLst><a:ext uri=\"{11111111-2222-3333-4444-555555555555}\"><x:meta x:kind=\"camera\"/></a:ext></a:extLst>"), "{xml}");
    assert!(xml.contains("xmlns:x=\"urn:custom-metadata\""), "its prefix stays bound: {xml}");
}

#[test]
fn an_unrelated_href_in_a_feed_survives_export() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" xmlns:x=\"urn:custom-metadata\">",
        "<alf:backgroundProps><x:source x:href=\"urn:camera:1\"/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<x:source x:href=\"urn:camera:1\"/>"), "unrelated metadata survives: {xml}");
    assert!(xml.contains("xmlns:x=\"urn:custom-metadata\""), "its prefix stays bound: {xml}");
}
#[test]
fn a_feed_carrying_a_relationship_reference_is_rejected_on_export() {
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">",
        "<alf:backgroundProps><alf:Custom r:link=\"rId999\"/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("rId999"), "{xml}");
    assert!(xml.contains("<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>"), "{xml}");

    // Namespace-aware: an alternate prefix bound to the relationships namespace is rejected too.
    let raw = concat!(
        "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" xmlns:rel=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
        "<alf:backgroundProps><alf:Custom rel:link=\"rId7\"/></alf:backgroundProps>",
        "</alf:liveFeedProps>"
    );
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if let Some(c) = &mut sh.cameo {
                c.raw = Some(raw.to_string());
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("rId7"), "{xml}");
}
