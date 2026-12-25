//! A picture carrying an `asvg:svgBlip` beside its raster fallback keeps both across import and
//! save.

use std::io::{Cursor, Read, Write};

use deckcraft_geom::Xfrm;
use deckcraft_model::style::PictureFill;
use deckcraft_model::{Presentation, Shape, ShapeId, ShapeKind, defaults};

const SVG_EXT_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
const SVG_BYTES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#;

fn png_bytes() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([10, 120, 220])))
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

fn read_entry(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut data = Vec::new();
    z.by_name(name).unwrap_or_else(|e| panic!("missing {name}: {e}")).read_to_end(&mut data).expect("read");
    data
}

fn picture_with_svg_blip(png: &[u8]) -> Vec<u8> {
    let mut p = defaults::new_presentation(None);
    let media = p.add_media("fallback.png", "image/png", png.to_vec()).expect("media");
    let id = ShapeId(p.alloc_id().expect("ids"));
    let first = p.slides[0].id;
    p.slide_mut(first).expect("slide").shapes.push(Shape {
        id,
        name: "SvgPicture".into(),
        xfrm: Some(Xfrm::new(10.0, 20.0, 120.0, 120.0)),
        kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
        ..Default::default()
    });
    let base = deckcraft_pptx::export(&p).expect("export base");

    let mut z = zip::ZipArchive::new(Cursor::new(&base)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    let mut saw_slide = false;
    let mut saw_rels = false;
    let mut saw_types = false;
    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let name = f.name().to_string();
        let mut d = Vec::new();
        f.read_to_end(&mut d).expect("read");
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(d).expect("utf8");
            let start = xml.find("<a:blip ").expect("a:blip");
            let end = start + xml[start..].find("/>").expect("self-closing a:blip");
            let blip = &xml[start..end];
            assert!(blip.contains("r:embed=") && !blip.contains('>'), "unexpected blip: {blip}");
            let replacement = format!(
                "{blip}><a:extLst><a:ext uri=\"{SVG_EXT_URI}\"><asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=\"rIdSvgBlip\"/></a:ext></a:extLst></a:blip>"
            );
            d = format!("{}{replacement}{}", &xml[..start], &xml[end + 2..]).into_bytes();
            saw_slide = true;
        } else if name == "ppt/slides/_rels/slide1.xml.rels" {
            let xml = String::from_utf8(d).expect("utf8");
            let rel = "<Relationship Id=\"rIdSvgBlip\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"../media/icon.svg\"/>";
            d = xml.replacen("</Relationships>", &format!("{rel}</Relationships>"), 1).into_bytes();
            saw_rels = true;
        } else if name == "[Content_Types].xml" {
            let xml = String::from_utf8(d).expect("utf8");
            d = if xml.contains("Extension=\"svg\"") {
                xml.into_bytes()
            } else {
                xml.replacen("</Types>", "<Default Extension=\"svg\" ContentType=\"image/svg+xml\"/></Types>", 1).into_bytes()
            };
            saw_types = true;
        }
        out.start_file(name, o).expect("start");
        out.write_all(&d).expect("write");
    }
    assert!(saw_slide && saw_rels && saw_types, "base deck missing expected parts");
    out.start_file("ppt/media/icon.svg", o).expect("start svg");
    out.write_all(SVG_BYTES).expect("write svg");
    out.finish().expect("finish").into_inner()
}

fn assert_picture_has_both(p: &Presentation, png: &[u8]) {
    let sh = p.slides[0].shapes.iter().find(|s| s.name == "SvgPicture").expect("SvgPicture");
    let ShapeKind::Picture { fill } = &sh.kind else { panic!("expected picture shape") };
    let raster = p.media(fill.media).expect("raster fallback media");
    assert_eq!(raster.data.as_slice(), png, "raster fallback bytes preserved");
    let svg_id = fill.svg.expect("svgBlip media preserved");
    let svg = p.media(svg_id).expect("svg media");
    assert_eq!(svg.content_type, "image/svg+xml");
    assert_eq!(svg.data.as_slice(), SVG_BYTES, "svg bytes preserved");
}

#[test]
fn pptx_save_keeps_svg_blip_beside_raster_fallback() {
    let png = png_bytes();
    let input = picture_with_svg_blip(&png);
    let imported = deckcraft_pptx::import(&input).expect("import");
    assert_picture_has_both(&imported, &png);

    let saved = deckcraft_pptx::export(&imported).expect("export");
    let mut z = zip::ZipArchive::new(Cursor::new(&saved)).expect("zip");
    let mut svg_parts = Vec::new();
    let mut png_parts = Vec::new();
    for i in 0..z.len() {
        let name = z.by_index(i).expect("entry").name().to_string();
        if name.starts_with("ppt/media/") && name.ends_with(".svg") {
            svg_parts.push(name);
        } else if name.starts_with("ppt/media/") && name.ends_with(".png") {
            png_parts.push(name);
        }
    }
    assert_eq!(svg_parts.len(), 1, "expected one saved .svg part: {svg_parts:?}");
    assert_eq!(png_parts.len(), 1, "expected one saved .png part: {png_parts:?}");
    assert_eq!(read_entry(&saved, &svg_parts[0]), SVG_BYTES);
    assert_eq!(read_entry(&saved, &png_parts[0]), png);

    let slide = deckcraft_pptx::parse_xml(&read_entry(&saved, "ppt/slides/slide1.xml")).expect("slide xml");
    let ext_lst = slide.root.path(&["cSld", "spTree", "pic", "blipFill", "blip", "extLst"]).expect("blip extLst");
    let svg_rid = ext_lst
        .children_named("ext")
        .filter(|e| e.attr("uri") == Some(SVG_EXT_URI))
        .find_map(|e| e.child("svgBlip").and_then(|s| s.attr("r:embed")))
        .expect("asvg:svgBlip r:embed");
    let rels = deckcraft_pptx::parse_xml(&read_entry(&saved, "ppt/slides/_rels/slide1.xml.rels")).expect("slide rels");
    let target = rels
        .root
        .children_named("Relationship")
        .find(|r| r.attr("Id") == Some(svg_rid))
        .and_then(|r| r.attr("Target"))
        .expect("svg relationship target");
    assert_eq!(target.trim_start_matches("../"), svg_parts[0].trim_start_matches("ppt/"));

    let reopened = deckcraft_pptx::import(&saved).expect("reimport");
    assert_picture_has_both(&reopened, &png);
}
