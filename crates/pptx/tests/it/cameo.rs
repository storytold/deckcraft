//! Cameo round trips: the `alf:liveFeedProps` marker and the `asvg:svgBlip` placeholder.
//!
//! The decks are built in code, never produced by PowerPoint: an SVG placeholder we draw and an
//! ordinary PNG for the checked-in-picture case.

use std::io::{Cursor, Read, Write};

use deckcraft_geom::Xfrm;
use deckcraft_model::style::PictureFill;
use deckcraft_model::{Cameo, Geom, Presentation, Shape, ShapeId, ShapeKind, defaults};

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

fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).expect("entry");
            let mut data = Vec::new();
            f.read_to_end(&mut data).expect("read");
            (f.name().to_string(), data)
        })
        .collect()
}

fn rezip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        out.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).expect("start");
        out.write_all(data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

fn rewrite_part(bytes: &[u8], part_name: &str, edit: impl FnOnce(&str) -> String) -> Vec<u8> {
    let mut es = entries(bytes);
    let (_, data) = es.iter_mut().find(|(name, _)| name == part_name).expect("part");
    let xml = String::from_utf8(std::mem::take(data)).expect("utf8");
    let edited = edit(&xml);
    assert_ne!(edited, xml, "the edit changed {part_name}");
    *data = edited.into_bytes();
    rezip(&es)
}

fn picture(media: deckcraft_model::MediaId, id: ShapeId, cameo: bool) -> Shape {
    Shape {
        id,
        name: if cameo { "Camera 1" } else { "Picture 1" }.into(),
        xfrm: Some(Xfrm::new(300.0, 200.0, 162.0, 162.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
        geom: Geom::preset("rect"),
        cameo: cameo.then(Cameo::live),
        ..Default::default()
    }
}

/// A deck whose slides hold one picture each with the same shape id; `cameos[i]` marks slide i's
/// picture as a Cameo.
fn picture_deck(cameos: &[bool]) -> Presentation {
    let mut p = defaults::new_presentation(None);
    let layout = p.slides[0].layout;
    let media = p.add_media("cameo-placeholder.svg", "image/svg+xml", svg()).expect("media");
    let id = ShapeId(p.alloc_id().expect("id"));
    p.slides.clear();
    for &is_cameo in cameos {
        let mut slide = defaults::new_slide(&mut p, layout).expect("slide");
        slide.shapes.clear();
        slide.shapes.push(picture(media, id, is_cameo));
        p.slides.push(std::sync::Arc::new(slide));
    }
    p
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
    assert!(
        xml.contains(
            "<a:blip><a:extLst><a:ext uri=\"{96DAC541-7B7A-43D3-8B79-37D633B846F1}\"><asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=\"rId"
        ),
        "{xml}"
    );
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
    let blip = xml.find("<a:blip>").expect("an open blip in {xml}");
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

/// A feed inheriting `alf` and another prefix from the slide root: both travel with the kept feed,
/// so a feed child using the second prefix is not left unbound on export.
#[test]
fn a_feed_using_namespaces_bound_on_the_slide_root_keeps_both_bindings() {
    const FEED: &str = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>";
    let bytes = rewrite_part(&deckcraft_pptx::export(&deck("cameo-placeholder.svg", svg())).expect("export"), "ppt/slides/slide1.xml", |xml| {
        let xml =
            xml.replacen("<p:sld ", "<p:sld xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" xmlns:x=\"urn:test:bg\" ", 1);
        let child = "<alf:liveFeedProps><alf:backgroundProps x:flag=\"1\"><x:bg/></alf:backgroundProps></alf:liveFeedProps>";
        xml.replacen(FEED, child, 1)
    });
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let kept = q.slides[0].shapes.iter().find(|s| s.is_cameo()).and_then(|s| s.cameo.as_ref()).and_then(|c| c.raw.clone()).expect("kept feed");
    assert!(kept.contains("xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\""), "{kept}");
    assert!(kept.contains("xmlns:x=\"urn:test:bg\""), "{kept}");
    let xml = part(&deckcraft_pptx::export(&q).expect("export"), "ppt/slides/slide1.xml");
    assert!(xml.contains("xmlns:x=\"urn:test:bg\""), "the child prefix is bound on export: {xml}");
    assert!(xml.contains("<x:bg/>") && xml.contains("x:flag=\"1\""), "{xml}");
}

/// A descendant declaration of `alf` must not stop the root from getting the ancestor binding it
/// uses: the feed root still exports with `xmlns:alf` declared.
#[test]
fn a_descendant_alf_declaration_does_not_hide_the_root_binding() {
    const FEED: &str = "<alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/>";
    let bytes = rewrite_part(&deckcraft_pptx::export(&deck("cameo-placeholder.svg", svg())).expect("export"), "ppt/slides/slide1.xml", |xml| {
        let xml = xml.replacen("<p:sld ", "<p:sld xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\" ", 1);
        let child = "<alf:liveFeedProps><alf:backgroundProps><alf:Blur xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\"/></alf:backgroundProps></alf:liveFeedProps>";
        xml.replacen(FEED, child, 1)
    });
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let kept = q.slides[0].shapes.iter().find(|s| s.is_cameo()).and_then(|s| s.cameo.as_ref()).and_then(|c| c.raw.clone()).expect("kept feed");
    assert!(
        kept.starts_with("<alf:liveFeedProps") && kept.contains("xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\""),
        "{kept}"
    );
    let xml = part(&deckcraft_pptx::export(&q).expect("export"), "ppt/slides/slide1.xml");
    assert!(
        xml.contains("><alf:liveFeedProps xmlns:alf=\"http://schemas.microsoft.com/office/drawing/2021/livefeed\">"),
        "the exported feed root binds alf: {xml}"
    );
}

/// A listed slide that cannot be read is skipped by the importer; the Cameo marker on the next
/// slide must stay on that slide instead of drifting onto the slide after it.
#[test]
fn a_cameo_after_an_unreadable_slide_stays_on_its_own_slide() {
    let p = picture_deck(&[false, true, false]);
    let mut es = entries(&deckcraft_pptx::export(&p).expect("export"));
    es.iter_mut().find(|(n, _)| n == "ppt/slides/slide1.xml").expect("slide1").1 = b"<p:sld".to_vec();
    let bytes = rezip(&es);
    for q in [
        deckcraft_pptx::import(&bytes).expect("import"),
        deckcraft_pptx::import_report(&bytes).expect("import report").0,
        deckcraft_pptx::import_with_chart_budget(&bytes, usize::MAX).expect("import with chart budget"),
    ] {
        assert_eq!(q.slides.len(), 2, "the unreadable slide is left out");
        let flags: Vec<bool> = q.slides.iter().map(|s| s.shapes.iter().any(|sh| sh.is_cameo())).collect();
        assert_eq!(flags, vec![true, false], "the Cameo stays on the retained second slide");
    }
}

/// A repeated `sldId` naming the same part is deduplicated by the importer; the second listed
/// slide must not inherit the first slide's Cameo marker.
#[test]
fn a_repeated_slide_entry_does_not_shift_a_cameo_onto_the_next_slide() {
    let p = picture_deck(&[true, false]);
    let bytes = rewrite_part(&deckcraft_pptx::export(&p).expect("export"), "ppt/presentation.xml", |xml| {
        let start = xml.find("<p:sldIdLst>").expect("slide list") + "<p:sldIdLst>".len();
        let end = xml.find("</p:sldIdLst>").expect("slide list end");
        let inner = &xml[start..end];
        let first_end = inner.find("/>").expect("first sldId") + 2;
        let repeated = format!("{}{inner}", &inner[..first_end]);
        format!("{}{}{}", &xml[..start], repeated, &xml[end..])
    });
    for q in [
        deckcraft_pptx::import(&bytes).expect("import"),
        deckcraft_pptx::import_report(&bytes).expect("import report").0,
        deckcraft_pptx::import_with_chart_budget(&bytes, usize::MAX).expect("import with chart budget"),
    ] {
        assert_eq!(q.slides.len(), 2, "the repeated part is one slide");
        let flags: Vec<bool> = q.slides.iter().map(|s| s.shapes.iter().any(|sh| sh.is_cameo())).collect();
        assert_eq!(flags, vec![true, false], "the second slide's picture is not a Cameo");
    }
}

/// An SVG Cameo's blip names no image of its own; the extension's `r:embed` must still resolve to
/// the SVG part through the slide's relationships, or PowerPoint cannot draw the placeholder.
#[test]
fn an_svg_cameo_blip_extension_points_at_its_image_part() {
    let bytes = deckcraft_pptx::export(&deck("cameo-placeholder.svg", svg())).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(!xml.contains("<a:blip r:embed"), "the blip itself names no image: {xml}");
    let ext = xml.find("<asvg:svgBlip").expect("an svgBlip extension");
    let blip = &xml[ext..];
    let at = blip.find("r:embed=\"").expect("the extension names a relationship") + "r:embed=\"".len();
    let end = blip[at..].find('"').map(|o| at + o).expect("the attribute closes");
    let rid = &blip[at..end];
    let rels = part(&bytes, "ppt/slides/_rels/slide1.xml.rels");
    let rel = rels.find(&format!("Id=\"{rid}\"")).expect("the extension's relationship exists");
    let tail = &rels[rel..];
    let ts = tail.find("Target=\"").expect("the relationship has a target") + "Target=\"".len();
    let te = tail[ts..].find('"').map(|o| ts + o).expect("the target closes");
    assert!(tail[ts..te].ends_with("image1.svg"), "the relationship names the SVG part: {}", &tail[ts..te]);
    assert!(entries(&bytes).iter().any(|(name, _)| name == "ppt/media/image1.svg"), "the SVG part is in the package");
}

/// Add one image part and its relationship to slide 1, returning the new package and the new
/// relationship id.
fn add_slide_media(bytes: &[u8], name: &str, data: &[u8], content_type: &str) -> (Vec<u8>, String) {
    let mut es = entries(bytes);
    let ext = name.rsplit_once('.').map(|(_, e)| e).expect("extension");
    let ct_at = es.iter().position(|(n, _)| n == "[Content_Types].xml").expect("content types");
    let ct = String::from_utf8(es[ct_at].1.clone()).expect("utf8");
    if !ct.contains(&format!("Extension=\"{ext}\"")) {
        let insert = format!("<Default Extension=\"{ext}\" ContentType=\"{content_type}\"/>");
        let at = ct.find("</Types>").expect("types close");
        es[ct_at].1 = format!("{}{}{}", &ct[..at], insert, &ct[at..]).into_bytes();
    }
    es.push((name.to_string(), data.to_vec()));
    let rels_name = "ppt/slides/_rels/slide1.xml.rels";
    let rels_at = es.iter().position(|(n, _)| n == rels_name).expect("slide rels");
    let rels = String::from_utf8(es[rels_at].1.clone()).expect("utf8");
    let mut n = 1u32;
    while rels.contains(&format!("Id=\"rId{n}\"")) {
        n += 1;
    }
    let rid = format!("rId{n}");
    let file = name.rsplit('/').next().expect("file");
    let rel = format!(
        "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"../media/{file}\"/>"
    );
    let at = rels.rfind("</Relationships>").expect("rels close");
    es[rels_at].1 = format!("{}{}{}", &rels[..at], rel, &rels[at..]).into_bytes();
    (rezip(&es), rid)
}

/// Move the first blip's `r:embed` into the `asvg:svgBlip` extension form PowerPoint writes for a
/// vector placeholder.
fn blip_to_svg_extension(xml: &str) -> String {
    let bl = xml.find("<a:blip r:embed=\"").expect("an embedded blip");
    let start = bl + "<a:blip r:embed=\"".len();
    let end = xml[start..].find('"').map(|o| start + o).expect("rid closes");
    let rid = &xml[start..end];
    let tail = end + 1 + if xml[end + 1..].starts_with("/>") { 2 } else { 1 };
    let replacement = format!(
        "<a:blip><a:extLst><a:ext uri=\"{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}\"><asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=\"{rid}\"/></a:ext></a:extLst></a:blip>"
    );
    format!("{}{}{}", &xml[..bl], replacement, &xml[tail..])
}

/// The presentation extension stores the original file name of every media part the writer
/// renames. A vector placeholder's SVG is registered by the SVG-blip fill pass, so the name must
/// be restored after that pass, or the imported item keeps the generated `imageN.svg`.
#[test]
fn a_saved_media_name_survives_an_svg_blip_import() {
    let p = deck("cameo-placeholder.svg", svg());
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let pres = part(&bytes, "ppt/presentation.xml");
    assert!(pres.contains("n=\"cameo-placeholder.svg\""), "the original name is saved: {pres}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    assert!(
        q.media.iter().any(|m| m.name == "cameo-placeholder.svg"),
        "the saved name survives: {:?}",
        q.media.iter().map(|m| &m.name).collect::<Vec<_>>()
    );
}

/// The shared reader reallocates raw ids at or above `1<<30`, and the SVG-blip fill pass must key
/// its fill by the imported model id, not the raw `cNvPr` id, or the placeholder loses its fill.
#[test]
fn an_svg_cameo_with_a_high_raw_id_keeps_its_fill() {
    let mut p = deck("cameo-placeholder.svg", svg());
    if let Some(s) = p.slides.first_mut() {
        for sh in &mut std::sync::Arc::make_mut(s).shapes {
            if matches!(sh.kind, ShapeKind::Picture { .. }) {
                sh.id = ShapeId(1 << 30);
            }
        }
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    assert!(xml.contains("<asvg:svgBlip"), "the placeholder is SVG-only: {xml}");
    assert!(!xml.contains("<a:blip r:embed"), "the blip carries no image of its own: {xml}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let sh = q.slides[0].shapes.iter().find(|s| matches!(s.kind, ShapeKind::Picture { .. })).expect("picture");
    let ShapeKind::Picture { fill } = &sh.kind else { panic!("picture: {:?}", sh.kind) };
    assert_eq!(q.media(fill.media).map(|m| m.content_type.as_str()), Some("image/svg+xml"));
}

/// A `p:pic` carrying a video and an SVG-only poster blip imports as a media clip; restoring the
/// poster fill must keep the clip and its playback data rather than replace it with a picture.
#[test]
fn a_media_clip_keeps_its_clip_when_its_poster_is_svg_only() {
    let mut p = defaults::new_presentation(None);
    let video = p.add_media("clip.mp4", "video/mp4", b"not-really-a-video".to_vec()).expect("video");
    let poster = p.add_media("poster.svg", "image/svg+xml", svg()).expect("poster");
    let id = ShapeId(p.alloc_id().expect("id"));
    let clip = deckcraft_model::MediaClip { media: video, video: true, poster: Some(poster), crop: [0.1, 0.2, 0.05, 0.15], ..Default::default() };
    let shape = Shape {
        id,
        name: "Film".into(),
        xfrm: Some(Xfrm::new(100.0, 100.0, 240.0, 135.0)),
        kind: ShapeKind::Media(clip),
        geom: Geom::preset("rect"),
        ..Default::default()
    };
    if let Some(s) = p.slides.first_mut() {
        std::sync::Arc::make_mut(s).shapes.push(shape);
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let bytes = rewrite_part(&bytes, "ppt/slides/slide1.xml", blip_to_svg_extension);
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let sh = q.slides[0].shapes.iter().find(|s| s.name == "Film").expect("film");
    let ShapeKind::Media(kept) = &sh.kind else { panic!("the media clip is kept: {:?}", sh.kind) };
    assert!(kept.video);
    assert_eq!(q.media(kept.media).map(|m| m.content_type.as_str()), Some("video/mp4"));
    let poster = kept.poster.expect("the SVG poster is restored");
    assert_eq!(q.media(poster).map(|m| m.content_type.as_str()), Some("image/svg+xml"));
}

/// The shared reader keeps the `mc:Fallback` when the `mc:Choice` requires `asvg`. The SVG fill
/// pass must resolve markup compatibility the same way: the fallback raster fill stays, instead of
/// the inactive choice's vector placeholder overwriting it.
#[test]
fn an_alternate_content_svg_choice_keeps_the_fallback_raster_fill() {
    let bytes = deckcraft_pptx::export(&deck("still.png", png())).expect("export");
    let (bytes, rid) = add_slide_media(&bytes, "ppt/media/vector.svg", &svg(), "image/svg+xml");
    let bytes = rewrite_part(&bytes, "ppt/slides/slide1.xml", |xml| {
        let start = xml.find("<p:pic>").expect("picture");
        let end = xml[start..].find("</p:pic>").map(|o| start + o + "</p:pic>".len()).expect("picture end");
        let fallback = &xml[start..end];
        let bl = fallback.find("<a:blip r:embed=\"").expect("an embedded blip");
        let bstart = bl + "<a:blip r:embed=\"".len();
        let bend = fallback[bstart..].find('"').map(|o| bstart + o).expect("rid closes");
        let tail = bend + 1 + if fallback[bend + 1..].starts_with("/>") { 2 } else { 1 };
        let replacement = format!(
            "<a:blip><a:extLst><a:ext uri=\"{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}\"><asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=\"{rid}\"/></a:ext></a:extLst></a:blip>"
        );
        let choice = format!("{}{}{}", &fallback[..bl], replacement, &fallback[tail..]);
        let wrapped = format!(
            "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice Requires=\"asvg\">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"
        );
        format!("{}{}{}", &xml[..start], wrapped, &xml[end..])
    });
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let sh = q.slides[0].shapes.iter().find(|s| s.is_cameo()).expect("cameo");
    let ShapeKind::Picture { fill } = &sh.kind else { panic!("picture: {:?}", sh.kind) };
    assert_eq!(
        q.media(fill.media).map(|m| m.content_type.as_str()),
        Some("image/png"),
        "the fallback raster fill is kept, not the inactive SVG choice"
    );
}

/// The saved media names can form a chain (`image1.svg` → `image2.svg`, `image2.svg` → `other.svg`):
/// restoring must resolve every pair against the imported names before renaming any, or the first
/// rename captures the second pair's item.
#[test]
fn restoring_saved_media_names_does_not_chain_into_another_part() {
    let first = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#111"/></svg>"##.to_vec();
    let second = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#222"/></svg>"##.to_vec();
    let mut p = defaults::new_presentation(None);
    let a = p.add_media("image2.svg", "image/svg+xml", first.clone()).expect("media");
    let b = p.add_media("other.svg", "image/svg+xml", second.clone()).expect("media");
    let (id_a, id_b) = (ShapeId(p.alloc_id().expect("id")), ShapeId(p.alloc_id().expect("id")));
    if let Some(s) = p.slides.first_mut() {
        let shapes = &mut std::sync::Arc::make_mut(s).shapes;
        shapes.push(picture(a, id_a, false));
        shapes.push(picture(b, id_b, false));
    }
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let pres = part(&bytes, "ppt/presentation.xml");
    assert!(pres.contains("p=\"image1.svg\" n=\"image2.svg\""), "the first rename is saved: {pres}");
    assert!(pres.contains("p=\"image2.svg\" n=\"other.svg\""), "the second rename is saved: {pres}");
    let q = deckcraft_pptx::import(&bytes).expect("import");
    let name_of = |data: &[u8]| q.media.iter().find(|m| m.data.as_slice() == data).map(|m| m.name.clone());
    assert_eq!(name_of(&first).as_deref(), Some("image2.svg"), "the renamed item keeps its saved name");
    assert_eq!(name_of(&second).as_deref(), Some("other.svg"), "the item that name landed on is not captured");
}
