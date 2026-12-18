//! Legacy OLE objects whose preview picture lives in the slide's VML drawing, and ActiveX controls
//! shown by their pictures.

use std::io::{Cursor, Read, Write};

use deckcraft_model::ShapeKind;
use deckcraft_model::defaults;

const FRAME: &str = r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="90" name="Object 3"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/presentationml/2006/ole"><p:oleObj spid="_x0000_s2050" name="Slide" r:id="rIdOle" progId="Thing.1"><p:embed/></p:oleObj></a:graphicData></a:graphic></p:graphicFrame>"#;

const VML: &str = r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><v:shape id="_x0000_s2049"><v:imagedata o:relid="rIdA"/></v:shape><v:shape id="_x0000_s2050" style='position:absolute;left:0;top:0;width:1in;height:1in'><v:imagedata o:relid="rIdB" o:title=""/></v:shape></xml>"#;

const VML_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdA" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/other.png"/><Relationship Id="rIdB" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/preview.png"/></Relationships>"#;

const SLIDE_RELS: &str = r#"<Relationship Id="rIdVml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing" Target="../drawings/vmlDrawing1.vml"/><Relationship Id="rIdPic" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/preview.png"/>"#;

/// An ActiveX control as PowerPoint writes it: a VML-only choice, and a fallback with its picture.
const CONTROLS: &str = r#"<p:controls><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:v="urn:schemas-microsoft-com:vml" Requires="v"><p:control spid="1137" name="CheckBox1" r:id="rIdX" imgW="1933560" imgH="514440"/></mc:Choice><mc:Fallback><p:control name="CheckBox1" r:id="rIdX" imgW="1933560" imgH="514440"><p:pic><p:nvPicPr><p:cNvPr id="4" name="CheckBox1"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rIdPic"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="12700" y="25400"/><a:ext cx="127000" cy="63500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:control></mc:Fallback></mc:AlternateContent><p:control name="NoPicture" r:id="rIdY"/></p:controls>"#;

fn image_bytes(v: u8, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([v, v, v]))).write_to(&mut out, format).expect("image");
    out.into_inner()
}

fn png(v: u8) -> Vec<u8> {
    image_bytes(v, image::ImageFormat::Png)
}

/// [`VML`] inside a conditional comment. The shared reader cannot parse the comment, so the
/// adapter's own fallback has to find the preview.
fn conditional_vml() -> String {
    let head = &VML[..VML.find('>').expect("xml start") + 1];
    format!(r#"{head}<!--[if gte vml 1]><v:shape id="_x0000_s1025" o:spid="_x0000_s2050"><v:imagedata o:relid="rIdB"/></v:shape><![endif]--></xml>"#)
}

/// A new deck whose first slide holds [`FRAME`], with the VML drawing, its rels and two pictures.
fn deck() -> Vec<u8> {
    deck_with(FRAME)
}

/// [`deck`] with `frames` in place of [`FRAME`].
fn deck_with(frames: &str) -> Vec<u8> {
    deck_with_vml(frames, VML)
}

/// [`deck`] with `frames` in place of [`FRAME`] and `vml` as the drawing.
fn deck_with_vml(frames: &str, vml: impl AsRef<[u8]>) -> Vec<u8> {
    deck_with_vml_preview(frames, vml, "preview.png", png(200), "")
}

/// [`deck`] with `vml` as the drawing, its preview picture at `ppt/media/{preview}`, and
/// `extra_types` appended inside `[Content_Types].xml`.
fn deck_with_vml_preview(frames: &str, vml: impl AsRef<[u8]>, preview: &str, preview_bytes: Vec<u8>, extra_types: &str) -> Vec<u8> {
    let bytes = deckcraft_pptx::export(&defaults::new_presentation(None)).expect("export");
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for i in 0..z.len() {
        let mut f = z.by_index(i).expect("entry");
        let mut d = vec![];
        f.read_to_end(&mut d).expect("read");
        let name = f.name().to_string();
        if name == "ppt/slides/slide1.xml" {
            let s = String::from_utf8(d).expect("utf8");
            let at = s.rfind("</p:spTree>").expect("spTree");
            let s = format!("{}{frames}{}", &s[..at], &s[at..]);
            let at = s.rfind("</p:cSld>").expect("cSld");
            d = format!("{}{CONTROLS}{}", &s[..at], &s[at..]).into_bytes();
        } else if name == "ppt/slides/_rels/slide1.xml.rels" {
            let s = String::from_utf8(d).expect("utf8");
            d = s.replace("</Relationships>", &format!("{SLIDE_RELS}</Relationships>")).into_bytes();
        } else if name == "[Content_Types].xml" && !extra_types.is_empty() {
            let s = String::from_utf8(d).expect("utf8");
            d = s.replace("</Types>", &format!("{extra_types}</Types>")).into_bytes();
        }
        out.start_file(name, o).expect("start");
        out.write_all(&d).expect("write");
    }
    let vml_rels = VML_RELS.replace("../media/preview.png", &format!("../media/{preview}"));
    let mut media = vec![("ppt/media/other.png".to_string(), png(10)), ("ppt/media/preview.png".to_string(), png(200))];
    if preview != "preview.png" {
        media.push((format!("ppt/media/{preview}"), preview_bytes));
    }
    for (name, data) in [
        ("ppt/drawings/vmlDrawing1.vml".to_string(), vml.as_ref().to_vec()),
        ("ppt/drawings/_rels/vmlDrawing1.vml.rels".to_string(), vml_rels.into_bytes()),
    ] {
        out.start_file(name, o).expect("start");
        out.write_all(&data).expect("write");
    }
    for (name, data) in media {
        out.start_file(name, o).expect("start");
        out.write_all(&data).expect("write");
    }
    out.finish().expect("finish").into_inner()
}

#[test]
fn an_ole_object_without_a_picture_shows_its_vml_preview() {
    let p = deckcraft_pptx::import(&deck()).expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), label, .. } = &s.kind else { panic!("{:?}", s.kind) };
    assert_eq!(label, "Thing.1");
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    // The shape whose id is the object's spid, not the first one in the drawing.
    assert_eq!(media.name, "preview.png");
}

#[test]
fn a_vml_preview_inside_a_conditional_comment_is_found_by_its_o_spid() {
    let p = deckcraft_pptx::import(&deck_with_vml(FRAME, conditional_vml())).expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    assert_eq!(p.media.iter().find(|x| x.id == *m).map(|x| x.name.as_str()), Some("preview.png"));
}

#[test]
fn conditional_vml_previews_keep_their_ole_associations_across_xml_encodings() {
    let second = FRAME.replace("id=\"90\" name=\"Object 3\"", "id=\"91\" name=\"Object 4\"").replace("_x0000_s2050", "_x0000_s2049");
    let frames = format!("{FRAME}{second}");
    let plain = VML.replace("id=\"_x0000_s2050\"", "id=\"_x0000_s1025\" o:spid=\"_x0000_s2050\"");
    let (root, shapes) = plain.split_once('>').expect("VML root");
    let shapes = shapes.strip_suffix("</xml>").expect("VML end");
    let conditional = format!("{root}><!--[if gte vml 1]>{shapes}<![endif]--></xml>");
    let utf8 = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>{conditional}");
    let utf16 = |xml: &str, little_endian| {
        let declaration = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>";
        let mut bytes = if little_endian { vec![0xff, 0xfe] } else { vec![0xfe, 0xff] };
        bytes.extend(
            declaration.encode_utf16().chain(xml.encode_utf16()).flat_map(|unit| if little_endian { unit.to_le_bytes() } else { unit.to_be_bytes() }),
        );
        bytes
    };
    let utf16_plain = utf16(&plain, true);
    let first_image = png(200);
    let second_image = png(10);

    for (encoding, vml) in [
        ("UTF-8 plain", plain.into_bytes()),
        ("UTF-8 conditional", utf8.as_bytes().to_vec()),
        ("UTF-8 BOM conditional", format!("\u{feff}{utf8}").into_bytes()),
        ("UTF-16LE plain", utf16_plain),
        ("UTF-16LE BOM conditional", utf16(&conditional, true)),
        ("UTF-16BE BOM conditional", utf16(&conditional, false)),
    ] {
        let p = deckcraft_pptx::import(&deck_with_vml(&frames, &vml)).expect("import");
        for (name, expected) in [("Object 3", &first_image), ("Object 4", &second_image)] {
            let shape = p.slides[0].shapes.iter().find(|s| s.name == name).expect("OLE frame");
            let ShapeKind::Opaque { preview: Some(preview), .. } = &shape.kind else {
                panic!("{encoding}: {name} must have a passive preview");
            };
            let media = p.media(*preview).expect("preview media");
            assert_eq!(media.data.as_slice(), expected.as_slice(), "{encoding}: {name} keeps its own image");
        }
    }
}

#[test]
fn a_vml_preview_uses_the_packages_declared_content_type() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(
        FRAME,
        conditional_vml(),
        "preview.dat",
        image_bytes(200, image::ImageFormat::Bmp),
        r#"<Override PartName="/ppt/media/preview.dat" ContentType="image/bmp"/>"#,
    ))
    .expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview.dat");
    assert_eq!(media.content_type, "image/bmp");
}

#[test]
fn a_declared_type_wins_over_its_extension() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(
        FRAME,
        conditional_vml(),
        "preview.bmp",
        image_bytes(202, image::ImageFormat::Bmp),
        r#"<Default Extension="bmp" ContentType="image/x-ms-bmp"/>"#,
    ))
    .expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview.bmp");
    assert_eq!(media.content_type, "image/x-ms-bmp");
}

#[test]
fn a_declared_octet_stream_wins_over_its_extension() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(
        FRAME,
        conditional_vml(),
        "preview2.png",
        png(203),
        r#"<Default Extension="png" ContentType="application/octet-stream"/>"#,
    ))
    .expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview2.png");
    assert_eq!(media.content_type, "application/octet-stream");
}

#[test]
fn an_empty_declaration_falls_back_to_the_extension() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(
        FRAME,
        conditional_vml(),
        "preview2.png",
        png(204),
        r#"<Override PartName="/ppt/media/preview2.png" ContentType=""/>"#,
    ))
    .expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview2.png");
    assert_eq!(media.content_type, "image/png");
}

#[test]
fn a_vml_preview_without_a_declaration_falls_back_to_its_extension() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(FRAME, conditional_vml(), "preview.jpe", image_bytes(201, image::ImageFormat::Jpeg), ""))
        .expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview.jpe");
    assert_eq!(media.content_type, "image/jpeg");
}

#[test]
fn a_vml_preview_without_a_declaration_falls_back_for_the_added_image_extensions() {
    for (i, (ext, content_type, format)) in [
        ("bmp", "image/bmp", image::ImageFormat::Bmp),
        ("tif", "image/tiff", image::ImageFormat::Tiff),
        ("tiff", "image/tiff", image::ImageFormat::Tiff),
        ("webp", "image/webp", image::ImageFormat::WebP),
    ]
    .into_iter()
    .enumerate()
    {
        let preview = format!("preview.{ext}");
        let p = deckcraft_pptx::import(&deck_with_vml_preview(FRAME, conditional_vml(), &preview, image_bytes(210 + i as u8, format), ""))
            .expect("import");
        let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
        let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{ext}: {:?}", s.kind) };
        let media = p.media.iter().find(|x| x.id == *m).expect("media");
        assert_eq!(media.name, preview);
        assert_eq!(media.content_type, content_type, "{ext}");
    }
}

#[test]
fn a_vml_preview_without_a_known_type_keeps_octet_stream() {
    let p = deckcraft_pptx::import(&deck_with_vml_preview(FRAME, conditional_vml(), "preview.unknown", png(220), "")).expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "Object 3").expect("frame");
    let ShapeKind::Opaque { preview: Some(m), .. } = &s.kind else { panic!("{:?}", s.kind) };
    let media = p.media.iter().find(|x| x.id == *m).expect("media");
    assert_eq!(media.name, "preview.unknown");
    assert_eq!(media.content_type, "application/octet-stream");
}

#[test]
fn activex_controls_show_their_pictures() {
    let p = deckcraft_pptx::import(&deck()).expect("import");
    let s = p.slides[0].shapes.iter().find(|s| s.name == "CheckBox1").expect("control picture");
    let ShapeKind::Picture { fill } = &s.kind else { panic!("{:?}", s.kind) };
    assert_eq!(p.media.iter().find(|m| m.id == fill.media).map(|m| m.name.as_str()), Some("preview.png"));
    let x = s.xfrm.expect("xfrm");
    assert_eq!((x.x, x.y, x.w, x.h), (1.0, 2.0, 10.0, 5.0));
    assert!(!p.slides[0].shapes.iter().any(|s| s.name == "NoPicture"), "a control without a picture draws nothing");
}

#[test]
fn import_report_warns_for_active_x_fallback_pictures_only() {
    let fallback_only = rewrite_package(&deck(), |name, data| {
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(data).expect("slide XML").replace("<p:control name=\"NoPicture\" r:id=\"rIdY\"/>", "");
            (name.into(), xml.into_bytes())
        } else {
            (name.into(), data)
        }
    });
    let slide = package_part(&fallback_only, "ppt/slides/slide1.xml");
    assert!(slide.contains("<mc:AlternateContent"));
    assert!(slide.contains("<mc:Fallback>"));
    assert!(!slide.contains("NoPicture"));
    let (_, _, warnings) = deckcraft_pptx::import_report(&fallback_only).expect("import ActiveX fallback deck");
    assert!(warnings.iter().any(|warning| warning.contains("ActiveX controls") && warning.contains("pictures")));

    let direct = rewrite_package(&deck(), |name, data| {
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(data).expect("slide XML").replace(CONTROLS, "<p:controls><p:control name=\"Direct\"/></p:controls>");
            (name.into(), xml.into_bytes())
        } else {
            (name.into(), data)
        }
    });
    assert!(!package_part(&direct, "ppt/slides/slide1.xml").contains("AlternateContent"));
    let (_, _, warnings) = deckcraft_pptx::import_report(&direct).expect("import direct ActiveX deck");
    assert!(warnings.iter().any(|warning| warning.contains("ActiveX controls")));

    let model3d_choice = rewrite_package(&fallback_only, |name, data| {
        if name == "ppt/slides/slide1.xml" {
            let xml = String::from_utf8(data).expect("slide XML").replacen(
                "<p:control spid=\"1137\" name=\"CheckBox1\" r:id=\"rIdX\" imgW=\"1933560\" imgH=\"514440\"/>",
                "<p:contentPart r:id=\"rIdModel\"/>",
                1,
            );
            (name.into(), xml.into_bytes())
        } else if name == "ppt/slides/_rels/slide1.xml.rels" {
            let xml = String::from_utf8(data).expect("slide relationships").replace(
                "</Relationships>",
                "<Relationship Id=\"rIdModel\" Type=\"http://schemas.microsoft.com/office/2017/06/relationships/model3d\" Target=\"../media/model.glb\"/></Relationships>",
            );
            (name.into(), xml.into_bytes())
        } else {
            (name.into(), data)
        }
    });
    let (_, _, warnings) = deckcraft_pptx::import_report(&model3d_choice).expect("import model3d choice");
    assert!(!warnings.iter().any(|warning| warning.contains("ActiveX controls")));

    let ordinary = deckcraft_pptx::export(&defaults::new_presentation(None)).expect("ordinary deck");
    let (_, _, warnings) = deckcraft_pptx::import_report(&ordinary).expect("import ordinary deck");
    assert!(!warnings.iter().any(|warning| warning.contains("ActiveX controls")));
}

fn package_part(bytes: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip package");
    let mut file = archive.by_name(name).expect("package part");
    let mut content = String::new();
    file.read_to_string(&mut content).expect("read package part");
    content
}

#[test]
fn import_warning_follows_presentation_slide_relationships() {
    let active_x = deck();
    let renamed = rewrite_package(&active_x, |name, data| {
        if name == "ppt/slides/slide1.xml" {
            ("ppt/slides/custom-name.xml".into(), data)
        } else if name == "ppt/_rels/presentation.xml.rels" {
            (name.into(), String::from_utf8(data).unwrap().replace("slides/slide1.xml", "slides/custom-name.xml").into_bytes())
        } else {
            (name.into(), data)
        }
    });
    let (_, _, warnings) = deckcraft_pptx::import_report(&renamed).expect("import renamed slide");
    assert!(warnings.iter().any(|warning| warning.contains("ActiveX controls")));

    let ordinary = deckcraft_pptx::export(&defaults::new_presentation(None)).expect("ordinary deck");
    let orphaned = rewrite_package(&ordinary, |name, data| (name.into(), data));
    let orphaned = add_package_part(&orphaned, "ppt/slides/orphan.xml", b"<p:sld><p:cSld><p:controls><p:control/></p:controls></p:cSld></p:sld>");
    let (_, _, warnings) = deckcraft_pptx::import_report(&orphaned).expect("import orphan control part");
    assert!(!warnings.iter().any(|warning| warning.contains("ActiveX controls")));
}

#[test]
fn import_warning_resolves_fallback_presentation_slide_list_and_duplicate_targets() {
    let fallback_slides = rewrite_package(&deck(), |name, data| {
        if name == "ppt/presentation.xml" {
            let xml = String::from_utf8(data).expect("presentation XML");
            let xml = xml
                .replacen(
                    "<p:sldIdLst>",
                    "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:p14=\"urn:deckcraft:test\"><mc:Choice Requires=\"p14\"><p:sldIdLst></p:sldIdLst></mc:Choice><mc:Fallback><p:sldIdLst>",
                    1,
                )
                .replacen("</p:sldIdLst>", "</p:sldIdLst></mc:Fallback></mc:AlternateContent>", 1);
            (name.into(), xml.into_bytes())
        } else {
            (name.into(), data)
        }
    });
    let presentation = package_part(&fallback_slides, "ppt/presentation.xml");
    assert!(presentation.contains("<mc:Fallback><p:sldIdLst>"));
    let (_, _, warnings) = deckcraft_pptx::import_report(&fallback_slides).expect("import fallback slide list");
    assert!(warnings.iter().any(|warning| warning.contains("ActiveX controls")));

    let duplicate_target = rewrite_package(&deck(), |name, data| {
        if name == "ppt/presentation.xml" {
            let xml = String::from_utf8(data).expect("presentation XML");
            let start = xml.find("<p:sldId ").expect("slide ID");
            let end = xml[start..].find("/>").expect("slide ID end") + start + 2;
            let entry = &xml[start..end];
            let id_start = entry.find("id=\"").expect("slide ID attribute") + 4;
            let id_end = entry[id_start..].find('"').expect("slide ID value end") + id_start;
            let next_id = entry[id_start..id_end].parse::<u32>().expect("numeric slide ID") + 1;
            let entry = format!("{}{}{}", &entry[..id_start], next_id, &entry[id_end..]);
            (name.into(), format!("{}{}{}", &xml[..end], entry, &xml[end..]).into_bytes())
        } else {
            (name.into(), data)
        }
    });
    let (_, _, warnings) = deckcraft_pptx::import_report(&duplicate_target).expect("import duplicate slide target");
    assert!(warnings.iter().any(|warning| warning.contains("ActiveX controls")));
}

fn rewrite_package(bytes: &[u8], mut rewrite: impl FnMut(&str, Vec<u8>) -> (String, Vec<u8>)) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip input");
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).expect("entry");
        let mut data = vec![];
        file.read_to_end(&mut data).expect("read entry");
        let (name, data) = rewrite(file.name(), data);
        output.start_file(name, zip::write::SimpleFileOptions::default()).expect("start entry");
        output.write_all(&data).expect("write entry");
    }
    output.finish().expect("finish zip").into_inner()
}

fn add_package_part(bytes: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip input");
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).expect("entry");
        let mut content = vec![];
        file.read_to_end(&mut content).expect("read entry");
        output.start_file(file.name(), zip::write::SimpleFileOptions::default()).expect("start entry");
        output.write_all(&content).expect("write entry");
    }
    output.start_file(name, zip::write::SimpleFileOptions::default()).expect("start orphan");
    output.write_all(data).expect("write orphan");
    output.finish().expect("finish zip").into_inner()
}

#[test]
fn many_objects_sharing_one_vml_drawing_each_get_their_preview() {
    // 200 frames look up the same drawing (it is parsed once); every other one names a shape id
    // the drawing doesn't have.
    let frames: String = (0..200)
        .map(|i| {
            let spid = match i % 4 {
                0 => "_x0000_s2050",
                1 => "_x0000_s9999",
                2 => "_x0000_s2049",
                _ => "missing",
            };
            FRAME.replace("id=\"90\" name=\"Object 3\"", &format!("id=\"{}\" name=\"Obj {i}\"", 1000 + i)).replace("_x0000_s2050", spid)
        })
        .collect();
    let p = deckcraft_pptx::import(&deck_with(&frames)).expect("import");
    for i in 0..200 {
        let s = p.slides[0].shapes.iter().find(|s| s.name == format!("Obj {i}")).expect("frame");
        let ShapeKind::Opaque { preview, .. } = &s.kind else { panic!("{:?}", s.kind) };
        let name = preview.and_then(|m| p.media.iter().find(|x| x.id == m)).map(|m| m.name.as_str());
        let want = match i % 4 {
            0 => Some("preview.png"),
            2 => Some("other.png"),
            _ => None,
        };
        assert_eq!(name, want, "frame {i}");
    }
}
