//! Pictures and picture fills that carry both a raster fallback (`a:blip r:embed`) and a vector
//! SVG (`asvg:svgBlip`) must keep both media parts, relationships, content types, and the
//! `svgBlip` extension element through a PPTX load/save round trip.

use std::io::{Cursor, Read, Write};

use deckcraft_model::defaults;

const SVG_EXT_URI: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";
const IMAGE_REL_TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

const SVG_BYTES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="navy"/></svg>"#;

const PIC_XML: &str = r#"<p:pic><p:nvPicPr><p:cNvPr id="50" name="Vector Picture"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rIdSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="1828800" cy="1828800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#;

const SHAPE_FILL_XML: &str = r#"<p:sp><p:nvSpPr><p:cNvPr id="51" name="Vector Fill Shape"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="3000000" y="914400"/><a:ext cx="1828800" cy="1828800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rIdSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:spPr></p:sp>"#;

fn sample_png() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([0x10, 0x20, 0x80, 0xFF])))
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

fn build_pptx_with_svg_blip(shape_xml: &str, png: &[u8], svg: &[u8]) -> Vec<u8> {
    let base = deckcraft_pptx::export(&defaults::new_presentation(None)).expect("base export");
    let mut z = zip::ZipArchive::new(Cursor::new(base)).expect("base zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();

    let extra_rels = format!(
        r#"<Relationship Id="rIdPng" Type="{IMAGE_REL_TYPE}" Target="../media/fallback.png"/><Relationship Id="rIdSvg" Type="{IMAGE_REL_TYPE}" Target="../media/vector.svg"/>"#
    );

    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let mut data = Vec::new();
        f.read_to_end(&mut data).expect("read");
        let name = f.name().to_string();
        if name == "ppt/slides/slide1.xml" {
            let s = String::from_utf8(data).expect("slide utf8");
            let at = s.rfind("</p:spTree>").expect("spTree");
            data = format!("{}{shape_xml}{}", &s[..at], &s[at..]).into_bytes();
        } else if name == "ppt/slides/_rels/slide1.xml.rels" {
            let s = String::from_utf8(data).expect("rels utf8");
            data = s.replace("</Relationships>", &format!("{extra_rels}</Relationships>")).into_bytes();
        } else if name == "[Content_Types].xml" {
            let mut s = String::from_utf8(data).expect("types utf8");
            if !s.contains(r#"Extension="png""#) {
                s = s.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#);
            }
            if !s.contains(r#"Extension="svg""#) {
                s = s.replace("</Types>", r#"<Default Extension="svg" ContentType="image/svg+xml"/></Types>"#);
            }
            data = s.into_bytes();
        }
        out.start_file(name, o).expect("start");
        out.write_all(&data).expect("write");
    }

    for (name, bytes) in [("ppt/media/fallback.png", png), ("ppt/media/vector.svg", svg)] {
        out.start_file(name, o).expect("start media");
        out.write_all(bytes).expect("write media");
    }

    out.finish().expect("finish").into_inner()
}

fn read_zip_entry(pptx: &[u8], name: &str) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(Cursor::new(pptx)).expect("zip");
    let mut f = z.by_name(name).unwrap_or_else(|e| panic!("missing zip entry {name}: {e}"));
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).expect("read");
    buf
}

fn resolve_slide_target(target: &str) -> String {
    if let Some(rest) = target.strip_prefix("../") {
        format!("ppt/{rest}")
    } else if let Some(rest) = target.strip_prefix('/') {
        rest.to_string()
    } else {
        format!("ppt/slides/{target}")
    }
}

fn assert_saved_blip_has_raster_and_svg(saved: &[u8], shape_tag: &str, shape_name: &str, expected_png: &[u8], expected_svg: &[u8]) {
    // Content types must declare both png and svg.
    let ct_bytes = read_zip_entry(saved, "[Content_Types].xml");
    let ct_doc = deckcraft_pptx::parse_xml(&ct_bytes).expect("parse content types");
    let has_content_type = |ext: &str, expected_ct: &str| {
        ct_doc
            .root
            .children_named("Default")
            .any(|el| el.attr("Extension").is_some_and(|e| e.eq_ignore_ascii_case(ext)) && el.attr("ContentType") == Some(expected_ct))
            || ct_doc.root.children_named("Override").any(|el| {
                el.attr("PartName").is_some_and(|p| p.to_ascii_lowercase().ends_with(&format!(".{ext}")))
                    && el.attr("ContentType") == Some(expected_ct)
            })
    };
    assert!(has_content_type("png", "image/png"), "[Content_Types].xml missing image/png: {}", String::from_utf8_lossy(&ct_bytes));
    assert!(has_content_type("svg", "image/svg+xml"), "[Content_Types].xml missing image/svg+xml: {}", String::from_utf8_lossy(&ct_bytes));

    // Locate the shape and its blipFill in slide1.xml.
    let slide_bytes = read_zip_entry(saved, "ppt/slides/slide1.xml");
    let slide_doc = deckcraft_pptx::parse_xml(&slide_bytes).expect("parse slide1.xml");
    let sp_tree = slide_doc.root.path(&["cSld", "spTree"]).expect("spTree");
    let shape = sp_tree
        .children_named(shape_tag)
        .find(|el| {
            el.elements().find(|c| c.local().starts_with("nv")).and_then(|nv| nv.child("cNvPr")).and_then(|c| c.attr("name")) == Some(shape_name)
        })
        .unwrap_or_else(|| panic!("missing <{shape_tag}> named {shape_name}: {}", String::from_utf8_lossy(&slide_bytes)));

    let blip_fill = if shape_tag == "pic" {
        shape.child("blipFill").expect("pic blipFill")
    } else {
        shape.path(&["spPr", "blipFill"]).expect("sp spPr/blipFill")
    };
    let blip = blip_fill.child("blip").expect("a:blip");
    let png_rid = blip.attr("embed").expect("a:blip r:embed");

    let ext_lst = blip.child("extLst").unwrap_or_else(|| panic!("a:blip missing a:extLst: {}", blip.to_xml()));
    let svg_ext = ext_lst
        .children_named("ext")
        .find(|e| e.attr("uri") == Some(SVG_EXT_URI))
        .unwrap_or_else(|| panic!("a:extLst missing svgBlip ext {SVG_EXT_URI}: {}", ext_lst.to_xml()));
    let svg_blip = svg_ext.child("svgBlip").unwrap_or_else(|| panic!("a:ext missing asvg:svgBlip: {}", svg_ext.to_xml()));
    let svg_rid = svg_blip.attr("embed").expect("asvg:svgBlip r:embed");
    assert_ne!(png_rid, svg_rid, "raster and svg blips should reference distinct relationships");

    // Resolve both relationships in slide1.xml.rels.
    let rels_bytes = read_zip_entry(saved, "ppt/slides/_rels/slide1.xml.rels");
    let rels_doc = deckcraft_pptx::parse_xml(&rels_bytes).expect("parse slide1.xml.rels");
    let find_rel = |rid: &str| {
        let rel = rels_doc
            .root
            .children_named("Relationship")
            .find(|r| r.attr("Id") == Some(rid))
            .unwrap_or_else(|| panic!("missing relationship {rid}: {}", String::from_utf8_lossy(&rels_bytes)));
        assert_eq!(rel.attr("Type"), Some(IMAGE_REL_TYPE), "relationship {rid} should have image type");
        resolve_slide_target(rel.attr("Target").expect("Target"))
    };

    let png_part = find_rel(png_rid);
    let svg_part = find_rel(svg_rid);
    assert!(png_part.ends_with(".png"), "expected .png target, got {png_part}");
    assert!(svg_part.ends_with(".svg"), "expected .svg target, got {svg_part}");

    // Verify both media parts survive with their original bytes.
    assert_eq!(read_zip_entry(saved, &png_part), expected_png, "raster PNG bytes changed");
    assert_eq!(read_zip_entry(saved, &svg_part), expected_svg, "SVG bytes changed");
}

#[test]
fn picture_with_raster_fallback_and_svg_blip_keeps_both_on_save() {
    let png = sample_png();
    let input = build_pptx_with_svg_blip(PIC_XML, &png, SVG_BYTES);

    let first_loaded = deckcraft_pptx::import(&input).expect("first import");
    let first_saved = deckcraft_pptx::export(&first_loaded).expect("first export");
    assert_saved_blip_has_raster_and_svg(&first_saved, "pic", "Vector Picture", &png, SVG_BYTES);

    // Survives a second load/save round trip as well.
    let second_loaded = deckcraft_pptx::import(&first_saved).expect("second import");
    let second_saved = deckcraft_pptx::export(&second_loaded).expect("second export");
    assert_saved_blip_has_raster_and_svg(&second_saved, "pic", "Vector Picture", &png, SVG_BYTES);
}

#[test]
fn shape_picture_fill_with_raster_fallback_and_svg_blip_keeps_both_on_save() {
    let png = sample_png();
    let input = build_pptx_with_svg_blip(SHAPE_FILL_XML, &png, SVG_BYTES);

    let loaded = deckcraft_pptx::import(&input).expect("import");
    let saved = deckcraft_pptx::export(&loaded).expect("export");
    assert_saved_blip_has_raster_and_svg(&saved, "sp", "Vector Fill Shape", &png, SVG_BYTES);
}
