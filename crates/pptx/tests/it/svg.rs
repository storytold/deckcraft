//! An SVG-only picture — a `<a:blip>` with no `r:embed` of its own, the image referenced only by
//! the `svgBlip` in the blip's `extLst` — keeps its image on import. This is how PowerPoint
//! writes an SVG picture when no raster fallback is embedded.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use deckcraft_model::style::PictureFill;
use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, Xfrm, defaults};

/// A small SVG: a red 40×20 rectangle.
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\" viewBox=\"0 0 40 20\"><rect width=\"40\" height=\"20\" fill=\"#e02020\"/></svg>";

fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).expect("entry");
            let mut d = vec![];
            f.read_to_end(&mut d).expect("read");
            (f.name().to_string(), d)
        })
        .collect()
}

fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (n, d) in files {
        z.start_file(n.as_str(), o).expect("start");
        z.write_all(d).expect("write");
    }
    z.finish().expect("finish").into_inner()
}

/// Rewrites one slide's picture the way PowerPoint writes an SVG-only picture: the blip
/// references no image; only the `svgBlip` in its `extLst` does. With `drop_xmlns`, the
/// `svgBlip` also loses its inline namespace declaration — the form other writers emit.
fn svg_only(files: &mut [(String, Vec<u8>)], slide: &str, drop_xmlns: bool) {
    let (_, data) = files.iter_mut().find(|(n, _)| n == slide).unwrap_or_else(|| panic!("{slide} missing"));
    let s = String::from_utf8(data.clone()).expect("utf8");
    // The blip's own `r:embed`, e.g. `<a:blip r:embed="rId4"`.
    let at = s.find("<a:blip r:embed=\"").expect("picture blip");
    let rid_end = at + "<a:blip r:embed=\"".len() + s[at + "<a:blip r:embed=\"".len()..].find('"').expect("quoted rid");
    let mut out = s.replacen(&s[at..rid_end + 1], "<a:blip", 1);
    if drop_xmlns {
        out = out.replacen(
            "<asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=",
            "<asvg:svgBlip r:embed=",
            1,
        );
    }
    *data = out.into_bytes();
}

fn picture<'a>(p: &'a Presentation, slide: usize, name: &str) -> &'a Shape {
    p.slides[slide].shapes.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} on slide {slide}"))
}

fn svg_deck() -> Presentation {
    let mut p = defaults::new_presentation(None);
    let media = p.add_media("icon.svg", "image/svg+xml", SVG.to_vec()).expect("media");
    let pic = Shape {
        id: ShapeId(101),
        name: "SvgPicture".into(),
        xfrm: Some(Xfrm::new(20.0, 10.0, 80.0, 40.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media, svg: Some(media), ..Default::default() } },
        ..Default::default()
    };
    Arc::make_mut(&mut p.slides[0]).shapes.push(pic);
    p
}

#[test]
fn an_svg_only_picture_keeps_its_image() {
    let mut files = entries(&deckcraft_pptx::export(&svg_deck()).expect("export"));
    let slide = files.iter().find(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).expect("slide part").0.clone();
    svg_only(&mut files, &slide, false);

    let imported = deckcraft_pptx::import(&zip_of(&files)).expect("import");
    let pic = picture(&imported, 0, "SvgPicture");
    let ShapeKind::Picture { fill } = &pic.kind else {
        panic!("the SVG-only picture lost its image");
    };
    assert_eq!(fill.svg, Some(fill.media), "the svgBlip reference is kept");
    let m = imported.media.iter().find(|m| m.id == fill.media).expect("image media");
    assert_eq!(m.content_type, "image/svg+xml");
    assert_eq!(m.data.as_slice(), SVG, "the SVG bytes survive unchanged");
}

#[test]
fn an_svg_only_picture_on_a_layout_keeps_its_image() {
    // A master logo PowerPoint writes as an SVG-only picture sits in a layout part, not a
    // slide: the rewrite covers those parts too, so the logo imports like a slide's picture.
    // The extension declares its namespace before its `uri` — writers order attributes freely —
    // so the rewrite must match the extension independently of attribute order.
    let mut files = entries(&deckcraft_pptx::export(&svg_deck()).expect("export"));
    let svg_part = files.iter().find(|(n, _)| n.starts_with("ppt/media/") && n.ends_with(".svg")).expect("svg media part").0.clone();
    let layout = "ppt/slideLayouts/slideLayout1.xml";
    let rels = "ppt/slideLayouts/_rels/slideLayout1.xml.rels";
    let pic = "<p:pic><p:nvPicPr><p:cNvPr id=\"999\" name=\"LayoutSvgPicture\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>\
         <p:blipFill><a:blip><a:extLst><a:ext xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" uri=\"{96DAC541-7B7A-43D3-8B79-37D633B846F1}\">\
         <asvg:svgBlip r:embed=\"rIdLayoutSvg\"/>\
         </a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></p:blipFill>\
         <p:spPr><a:xfrm><a:off x=\"100000\" y=\"100000\"/><a:ext cx=\"500000\" cy=\"300000\"/></a:xfrm>\
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>";
    let target = format!("../{}", svg_part.trim_start_matches("ppt/"));
    let (_, data) = files.iter_mut().find(|(n, _)| n == layout).expect("layout part");
    let xml = String::from_utf8(std::mem::take(data)).expect("utf8");
    let at = xml.find("</p:spTree>").expect("the layout has an spTree");
    *data = format!("{}{pic}{}", &xml[..at], &xml[at..]).into_bytes();
    let (_, rdata) = files.iter_mut().find(|(n, _)| n == rels).expect("layout rels");
    let rxml = String::from_utf8(std::mem::take(rdata)).expect("utf8");
    let at = rxml.find("</Relationships>").expect("the rels close");
    let rel = format!(
        "<Relationship Id=\"rIdLayoutSvg\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{target}\"/>"
    );
    *rdata = format!("{}{rel}{}", &rxml[..at], &rxml[at..]).into_bytes();

    let imported = deckcraft_pptx::import(&zip_of(&files)).expect("import");
    let pic = imported
        .masters
        .iter()
        .flat_map(|m| &m.layouts)
        .flat_map(|l| &l.shapes)
        .find(|s| s.name == "LayoutSvgPicture")
        .unwrap_or_else(|| panic!("the layout's SVG-only picture did not import"));
    let ShapeKind::Picture { fill } = &pic.kind else {
        panic!("the layout picture lost its image");
    };
    let m = imported.media.iter().find(|m| m.id == fill.media).expect("image media");
    assert_eq!(m.content_type, "image/svg+xml");
    assert_eq!(m.data.as_slice(), SVG, "the SVG bytes survive unchanged");
}

/// Flips bytes inside an entry's stored data so the entry fails its checksum when read: the
/// damage is in the data, between the local header and the next entry.
fn damage(bytes: &mut [u8], entry: &str) {
    let name = entry.as_bytes();
    let sig: &[u8] = b"PK\x03\x04";
    let mut i = 0;
    while let Some(p) = bytes[i..].windows(sig.len()).position(|w| w == sig) {
        let at = i + p;
        let namelen = u16::from_le_bytes(bytes[at + 26..at + 28].try_into().expect("namelen")) as usize;
        let extralen = u16::from_le_bytes(bytes[at + 28..at + 30].try_into().expect("extralen")) as usize;
        let csize = u32::from_le_bytes(bytes[at + 18..at + 22].try_into().expect("csize")) as usize;
        if &bytes[at + 30..at + 30 + namelen] == name {
            let data = at + 30 + namelen + extralen;
            assert!(csize >= 16, "the entry's data is large enough to damage");
            for b in &mut bytes[data..data + 16] {
                *b ^= 0xFF;
            }
            return;
        }
        i = at + sig.len();
    }
    panic!("{entry} has no local header");
}

#[test]
fn an_unreadable_slide_is_reported_lost_and_the_rest_still_imports() {
    // A deck whose rewrite runs — the first slide's picture is SVG-only — with the second
    // slide's XML damaged after the fact. One unreadable slide must not fail the import: the
    // shared importer reports it as lost, as it does for any malformed part.
    let mut p = defaults::new_presentation(None);
    let svg_media = p.add_media("icon.svg", "image/svg+xml", SVG.to_vec()).expect("svg media");
    let pic = Shape {
        id: ShapeId(101),
        name: "SvgPicture".into(),
        xfrm: Some(Xfrm::new(20.0, 10.0, 80.0, 40.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media: svg_media, svg: Some(svg_media), ..Default::default() } },
        ..Default::default()
    };
    Arc::make_mut(&mut p.slides[0]).shapes.push(pic);
    let layout = p.masters[0].layouts[0].id;
    let mut second = defaults::new_slide(&mut p, layout).expect("room for a second slide");
    second.shapes.push(Shape {
        id: ShapeId(201),
        name: "OtherPicture".into(),
        xfrm: Some(Xfrm::new(20.0, 60.0, 80.0, 40.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media: svg_media, ..Default::default() } },
        ..Default::default()
    });
    p.slides.push(Arc::new(second));

    let mut files = entries(&deckcraft_pptx::export(&p).expect("export"));
    let mut slides: Vec<String> =
        files.iter().filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).map(|(n, _)| n.clone()).collect();
    slides.sort();
    assert_eq!(slides.len(), 2, "the export has both slides");
    svg_only(&mut files, &slides[0], false);
    let mut bytes = zip_of(&files);
    damage(&mut bytes, &slides[1]);

    let (imported, lost) = deckcraft_pptx::import_checked(&bytes).expect("an unreadable slide does not fail the import");
    assert_eq!(imported.slides.len(), 1, "the readable slide still imports");
    let pic = picture(&imported, 0, "SvgPicture");
    let ShapeKind::Picture { fill } = &pic.kind else {
        panic!("the SVG-only picture lost its image");
    };
    let m = imported.media.iter().find(|m| m.id == fill.media).expect("svg media");
    assert_eq!(m.data.as_slice(), SVG, "the rewritten slide's SVG survives");
    assert!(lost.iter().any(|l| l.ends_with("slide2.xml")), "the unreadable slide is reported lost, got {lost:?}");
}

#[test]
fn a_damaged_part_does_not_drop_the_parts_after_it() {
    // The rewrite runs, and a part that sorts before `ppt/presentation.xml` is damaged: the
    // repack must still carry the parts after it, so the deck opens.
    let mut files = entries(&deckcraft_pptx::export(&svg_deck()).expect("export"));
    let slide = files.iter().find(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).expect("slide part").0.clone();
    svg_only(&mut files, &slide, false);
    let media = files.iter().find(|(n, _)| n.starts_with("ppt/media/")).expect("media part").0.clone();
    assert!(media.as_str() < "ppt/presentation.xml", "the test damages a part the presentation part sorts after");
    let mut bytes = zip_of(&files);
    damage(&mut bytes, &media);

    let imported = deckcraft_pptx::import(&bytes).expect("a damaged part does not truncate the deck");
    assert_eq!(imported.slides.len(), 1, "the deck still opens");
}

#[test]
fn fixing_svg_pictures_keeps_every_slide_and_image() {
    let mut p = defaults::new_presentation(None);
    let png = {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 128, 255]));
        let mut c = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut c, image::ImageFormat::Png).expect("PNG");
        c.into_inner()
    };
    let png_media = p.add_media("pic.png", "image/png", png.clone()).expect("png media");
    let svg_media = p.add_media("icon.svg", "image/svg+xml", SVG.to_vec()).expect("svg media");
    let png_pic = Shape {
        id: ShapeId(101),
        name: "PngPicture".into(),
        xfrm: Some(Xfrm::new(20.0, 10.0, 80.0, 40.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media: png_media, ..Default::default() } },
        ..Default::default()
    };
    Arc::make_mut(&mut p.slides[0]).shapes.push(png_pic);
    let layout = p.masters[0].layouts[0].id;
    let mut second = defaults::new_slide(&mut p, layout).expect("room for a second slide");
    second.shapes.push(Shape {
        id: ShapeId(201),
        name: "SvgPicture".into(),
        xfrm: Some(Xfrm::new(20.0, 10.0, 80.0, 40.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media: svg_media, svg: Some(svg_media), ..Default::default() } },
        ..Default::default()
    });
    p.slides.push(Arc::new(second));

    let mut files = entries(&deckcraft_pptx::export(&p).expect("export"));
    // The second slide's picture is SVG-only, written without the inline namespace. The first
    // slide keeps its plain PNG picture and must survive the rewrite of the second.
    let mut slides: Vec<String> =
        files.iter().filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).map(|(n, _)| n.clone()).collect();
    slides.sort();
    assert_eq!(slides.len(), 2, "the export has both slides");
    svg_only(&mut files, &slides[1], true);

    let imported = deckcraft_pptx::import(&zip_of(&files)).expect("import");
    assert_eq!(imported.slides.len(), 2, "no slide is dropped while another is rewritten");
    let png_shape = picture(&imported, 0, "PngPicture");
    let ShapeKind::Picture { fill } = &png_shape.kind else { panic!("the PNG picture lost its image") };
    let m = imported.media.iter().find(|m| m.id == fill.media).expect("png media");
    assert_eq!(m.data.as_slice(), png.as_slice(), "the PNG bytes survive unchanged");
    let svg_shape = picture(&imported, 1, "SvgPicture");
    let ShapeKind::Picture { fill } = &svg_shape.kind else { panic!("the SVG-only picture lost its image") };
    let m = imported.media.iter().find(|m| m.id == fill.media).expect("svg media");
    assert_eq!(m.content_type, "image/svg+xml");
    assert_eq!(m.data.as_slice(), SVG, "the SVG bytes survive unchanged");
}
