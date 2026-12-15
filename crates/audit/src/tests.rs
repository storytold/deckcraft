//! Golden tests build their own tiny `.pptx` packages in code (contributor-original
//! fixtures): no binary files, no Microsoft material. Names are made up; the XML
//! shapes follow ECMA-376 Part 1 (PresentationML/DrawingML) and Part 2 (OPC).

use std::io::{Cursor, Write};

use crate::{AuditError, audit_bytes};

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOC: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";

/// Assemble a ZIP package from `(name, bytes)` entries.
fn package(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A ZIP whose central directory lists `name` twice, both records pointing
/// at the same local entry: what a package with two entries for one part
/// name looks like to a reader. The `zip` writer refuses to build one, so
/// the duplicate central-directory record is spliced in by hand.
fn with_duplicate_central_entry(bytes: &[u8], name: &str) -> Vec<u8> {
    // End of central directory: the last 22 bytes, no comment.
    let eocd = bytes.len() - 22;
    assert_eq!(&bytes[eocd..eocd + 4], b"PK\x05\x06");
    let total = u16::from_le_bytes(bytes[eocd + 10..eocd + 12].try_into().unwrap());
    let cd_size = u32::from_le_bytes(bytes[eocd + 12..eocd + 16].try_into().unwrap()) as usize;
    let cd_offset = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    // Find the central-directory record for `name`.
    let mut pos = cd_offset;
    let mut record: Option<(usize, usize)> = None;
    while pos < cd_offset + cd_size {
        assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
        let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
        let comment_len = u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
        let len = 46 + name_len + extra_len + comment_len;
        if &bytes[pos + 46..pos + 46 + name_len] == name.as_bytes() {
            record = Some((pos, len));
            break;
        }
        pos += len;
    }
    let (start, len) = record.expect("entry to duplicate not found");
    let mut out = Vec::with_capacity(bytes.len() + len);
    out.extend_from_slice(&bytes[..eocd]);
    out.extend_from_slice(&bytes[start..start + len]);
    out.extend_from_slice(&bytes[eocd..]);
    // Bump the end-of-central-directory counts: one more entry, and the
    // central directory is one record larger. Its offset is unchanged.
    let new_eocd = out.len() - 22;
    out[new_eocd + 8..new_eocd + 10].copy_from_slice(&(total + 1).to_le_bytes());
    out[new_eocd + 10..new_eocd + 12].copy_from_slice(&(total + 1).to_le_bytes());
    out[new_eocd + 12..new_eocd + 16].copy_from_slice(&((cd_size + len) as u32).to_le_bytes());
    out
}

fn content_types() -> Vec<u8> {
    br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_vec()
}

fn root_rels() -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{OFFICE_DOC}" Target="ppt/presentation.xml"/></Relationships>"#
    )
    .into_bytes()
}

fn presentation() -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#
    )
    .into_bytes()
}

/// `ppt/_rels/presentation.xml.rels` with the given inner relationships.
fn pres_rels(inner: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}">{inner}</Relationships>"#).into_bytes()
}

/// `ppt/slides/_rels/slide1.xml.rels` with the given inner relationships.
fn slide_rels(inner: &str) -> Vec<u8> {
    pres_rels(inner)
}

fn slide(inner: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree>{inner}</p:spTree></p:cSld></p:sld>"#)
        .into_bytes()
}

fn plain_slide() -> Vec<u8> {
    slide("")
}

/// Minimal package with no hidden information: nothing to find.
fn clean_package() -> Vec<u8> {
    package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ])
}

fn findings_of(bytes: &[u8]) -> Vec<crate::AuditFinding> {
    audit_bytes(bytes).unwrap()
}

fn ids_of(bytes: &[u8]) -> Vec<String> {
    findings_of(bytes).iter().map(|f| f.id.clone()).collect()
}

#[test]
fn xml_deeper_than_importer_depth_is_an_error() {
    // Bounds match the pptx importer (depth 256): nesting past it must fail
    // closed, never scan partially.
    let nested = "<a:g>".repeat(300) + &"</a:g>".repeat(300);
    let deep_slide = slide(&nested);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &deep_slide),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Limit(_))));
}

const P_STRICT: &str = "http://purl.oclc.org/ooxml/presentationml/main";
const A_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const R_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const RT_SLIDE_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/slide";
const RT_OLE_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/oleObject";

#[test]
fn strict_package_is_scanned_not_skipped() {
    // Strict namespaces spell the same vocabularies with purl URIs: a hidden
    // Strict slide and a Strict comment author must both be found.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P_STRICT}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let authors = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmAuthorLst xmlns:p="{P_STRICT}"><p:cmAuthor id="7" name="Wren Kessler" initials="WK"/></p:cmAuthorLst>"#
    );
    let comment = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmLst xmlns:p="{P_STRICT}"><p:cm authorId="7" dt="2026-11-01T00:00:00Z"><p:text>Note.</p:text></p:cm></p:cmLst>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", hidden.as_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/commentAuthors.xml", authors.as_bytes()),
        ("ppt/comments/comment1.xml", comment.as_bytes()),
    ]);
    let ids = ids_of(&bytes);
    assert!(ids.contains(&"hidden/slide".to_string()), "{ids:?}");
    assert!(ids.contains(&"author-pii/comment".to_string()), "{ids:?}");
}

#[test]
fn strict_cropped_image_is_found() {
    let pic = format!(
        r#"<p:pic xmlns:p="{P_STRICT}" xmlns:a="{A_STRICT}" xmlns:r="{R_STRICT}"><p:blipFill><a:blip r:embed="rId9"/><a:srcRect l="25000" t="0" r="0" b="0"/></p:blipFill></p:pic>"#
    );
    let slide_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P_STRICT}" xmlns:a="{A_STRICT}" xmlns:r="{R_STRICT}"><p:cSld><p:spTree>{pic}</p:spTree></p:cSld></p:sld>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", slide_xml.as_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            &slide_rels(
                r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#,
            ),
        ),
        ("ppt/media/image1.png", b"fake"),
    ]);
    let ids = ids_of(&bytes);
    assert!(ids.contains(&"image/crop-retains-data".to_string()), "{ids:?}");
}

#[test]
fn slide_outside_conventional_directory_is_scanned() {
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(&format!(r#"<Relationship Id="rId2" Type="{RT_SLIDE_STRICT}" Target="custom/slide99.xml"/>"#)),
        ),
        ("ppt/custom/slide99.xml", hidden.as_bytes()),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    let hidden_slides: Vec<_> = findings.iter().filter(|f| f.id == "hidden/slide").collect();
    assert_eq!(hidden_slides.len(), 1, "{findings:?}");
    assert!(hidden_slides[0].location.contains("ppt/custom/slide99.xml"), "{hidden_slides:?}");
}

#[test]
fn rel_target_slide_uppercase_extension_is_scanned() {
    // A slide is a slide by its relationship type, not its file name: an
    // uppercase `.XML` target must be loaded and scanned like any other.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.XML"/>"#,
            ),
        ),
        ("ppt/slides/slide1.XML", hidden.as_bytes()),
        ("ppt/slides/_rels/slide1.XML.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    let hidden_slides: Vec<_> = findings.iter().filter(|f| f.id == "hidden/slide").collect();
    assert_eq!(hidden_slides.len(), 1, "{findings:?}");
    assert!(hidden_slides[0].location.contains("ppt/slides/slide1.XML"), "{hidden_slides:?}");
}

#[test]
fn rel_target_slide_without_extension_is_scanned() {
    // Same, for an extensionless slide part whose content type is supplied
    // by `[Content_Types].xml` override: the relationship still reaches it,
    // so the audit must scan it, not pass the deck.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let types = br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/slides/slide1" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>"#;
    let bytes = package(&[
        ("[Content_Types].xml", types),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1"/>"#,
            ),
        ),
        ("ppt/slides/slide1", hidden.as_bytes()),
        ("ppt/slides/_rels/slide1.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    let hidden_slides: Vec<_> = findings.iter().filter(|f| f.id == "hidden/slide").collect();
    assert_eq!(hidden_slides.len(), 1, "{findings:?}");
    assert!(hidden_slides[0].location.contains("ppt/slides/slide1"), "{hidden_slides:?}");
}

#[test]
fn duplicate_zip_part_names_are_rejected() {
    // Two central-directory entries share one part name. The `zip` reader
    // keys entries by name and silently keeps one copy, so the audit
    // cross-checks the raw central-directory count against the distinct
    // names the reader surfaces: a shortfall fails the audit closed
    // instead of scanning one copy and blessing the other.
    let base = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    let bytes = with_duplicate_central_entry(&base, "ppt/slides/slide1.xml");
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Limit(_))));
}

#[test]
fn zip64_entry_count_over_cap_is_rejected() {
    // 65,536 entries do not fit the 16-bit EOCD count, so the writer must
    // use the ZIP64 record: the audit must read the count from there and
    // reject the package as over the part cap, not miscount it.
    let slide = plain_slide();
    let names: Vec<String> = (0..65_536).map(|i| format!("ppt/slides/slide{i}.xml")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), slide.as_slice())).collect();
    let bytes = package(&entries);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Limit(_))));
}

#[test]
fn strict_ole_relationship_is_reported() {
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels(&format!(r#"<Relationship Id="rId9" Type="{RT_OLE_STRICT}" Target="other/thing.bin"/>"#))),
        ("ppt/slides/other/thing.bin", b"fake"),
    ]);
    let findings = findings_of(&bytes);
    assert!(findings.iter().any(|f| f.id == "active-content/ole" && f.location == "ppt/slides/other/thing.bin"), "{findings:?}");
}

#[test]
fn texts_of_rejects_malformed_document_boundary() {
    // core.xml is read through texts_of, which must enforce the same
    // document boundary as for_each_element: one root, nothing but
    // whitespace outside it.
    let variants = [
        // Two roots.
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>A</dc:creator></cp:coreProperties><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"/>"#,
        // Non-whitespace text outside the root.
        r#"junk<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"/>"#,
        // CDATA outside the root.
        r#"<![CDATA[x]]><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"/>"#,
    ];
    for core in variants {
        let bytes = package(&[
            ("[Content_Types].xml", &content_types()),
            ("_rels/.rels", &root_rels()),
            ("ppt/presentation.xml", &presentation()),
            (
                "ppt/_rels/presentation.xml.rels",
                &pres_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
                ),
            ),
            ("ppt/slides/slide1.xml", &plain_slide()),
            ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
            ("docProps/core.xml", core.as_bytes()),
        ]);
        assert!(matches!(audit_bytes(&bytes), Err(crate::AuditError::Xml(_, _))), "{core}");
    }
}

#[test]
fn cropped_blip_pointing_at_non_image_rel_is_not_a_crop() {
    let pic = format!(
        r#"<p:pic xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:blipFill><a:blip r:embed="rId9"/><a:srcRect l="25000" t="0" r="0" b="0"/></p:blipFill></p:pic>"#
    );
    let slide_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree>{pic}</p:spTree></p:cSld></p:sld>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", slide_xml.as_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            &slide_rels(
                r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/>"#,
            ),
        ),
        ("ppt/charts/chart1.xml", b"<chart/>"),
    ]);
    let ids = ids_of(&bytes);
    assert!(!ids.contains(&"image/crop-retains-data".to_string()), "{ids:?}");
}

#[test]
fn strict_extended_properties_are_found() {
    let app = r#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://purl.oclc.org/ooxml/officeDocument/extendedProperties"><Company>Acme Corp</Company><Manager>Jane Doe</Manager></Properties>"#;
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("docProps/app.xml", app.as_bytes()),
    ]);
    let findings = findings_of(&bytes);
    let ext: Vec<_> = findings.iter().filter(|f| f.id == "author-pii/extended-properties").collect();
    assert_eq!(ext.len(), 2, "{findings:?}");
    assert!(ext.iter().any(|f| f.detail == "Acme Corp"));
    assert!(ext.iter().any(|f| f.detail == "Jane Doe"));
}

#[test]
fn oversized_xml_part_is_limited_at_read_time() {
    // 100 MiB of one repeated byte, deflated so the ZIP stays small: the
    // read must fail with Limit at the 96 MiB XML cap, not buffer the part
    // and fail only later.
    let big = "a".repeat(100 * 1024 * 1024);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in [
        ("[Content_Types].xml", content_types()),
        ("_rels/.rels", root_rels()),
        ("ppt/presentation.xml", presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
    ] {
        writer.start_file(name, opts).unwrap();
        writer.write_all(&data).unwrap();
    }
    writer.start_file("ppt/slides/slide1.xml", opts).unwrap();
    writer.write_all(big.as_bytes()).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(matches!(audit_bytes(&bytes), Err(crate::AuditError::Limit(_))));
}

#[test]
fn finding_ids_are_stable() {
    let kinds = [
        (crate::FindingKind::NotesSlide, "notes/slide"),
        (crate::FindingKind::HiddenSlide, "hidden/slide"),
        (crate::FindingKind::CroppedImage, "image/crop-retains-data"),
        (crate::FindingKind::CommentAuthor, "author-pii/comment"),
        (crate::FindingKind::CorePropertiesAuthor, "author-pii/core-properties"),
        (crate::FindingKind::ExtendedProperties, "author-pii/extended-properties"),
        (crate::FindingKind::EmbeddedMedia, "media/metadata"),
        (crate::FindingKind::VbaProject, "active-content/vba"),
        (crate::FindingKind::OleEmbedding, "active-content/ole"),
        (crate::FindingKind::OrphanPart, "package/orphan-part"),
    ];
    for (kind, id) in kinds {
        assert_eq!(kind.id(), id, "finding ID changed");
    }
}

#[test]
fn hidden_slide_found() {
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(concat!(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
                r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>"#,
            )),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/slide2.xml", &hidden.into_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/slides/_rels/slide2.xml.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].id, "hidden/slide");
    assert_eq!(findings[0].severity, "warn");
    assert!(findings[0].location.contains("ppt/slides/slide2.xml"), "{}", findings[0].location);
}

#[test]
fn shown_slide_has_no_hidden_finding() {
    // `show` omitted or true means the slide is shown: no finding.
    for show in ["", r#" show="1""#, r#" show="true""#] {
        let sld = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}"{show}><p:cSld><p:spTree/></p:cSld></p:sld>"#);
        let bytes = package(&[
            ("[Content_Types].xml", &content_types()),
            ("_rels/.rels", &root_rels()),
            ("ppt/presentation.xml", &presentation()),
            (
                "ppt/_rels/presentation.xml.rels",
                &pres_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
                ),
            ),
            ("ppt/slides/slide1.xml", &sld.into_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ]);
        assert!(findings_of(&bytes).is_empty(), "show={show:?}");
    }
}

#[test]
fn notes_slide_found() {
    let notes = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:notes xmlns:p="{P}"><p:cSld><p:spTree/></p:cSld></p:notes>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/notesSlides/notesSlide1.xml", &notes.into_bytes()),
    ]);
    let findings = findings_of(&bytes);
    // The notes slide is reachable (not orphaned) via the slide rels? No:
    // nothing references it here, so it is both notes and orphan.
    assert!(findings.iter().any(|f| f.id == "notes/slide" && f.location == "ppt/notesSlides/notesSlide1.xml"));
}

#[test]
fn cropped_image_found() {
    // A picture cropped 10% from the left whose blip still points at the
    // full image part through the slide's relationships.
    let pic = format!(
        r#"<p:pic xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="10000" t="0" r="0" b="0"/></p:blipFill></p:pic>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &slide(&pic)),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            &slide_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#,
            ),
        ),
        ("ppt/media/image1.png", b"fake-png-bytes"),
    ]);
    let findings = findings_of(&bytes);
    // The crop finding plus the media part itself (reported as info).
    let crops: Vec<_> = findings.iter().filter(|f| f.id == "image/crop-retains-data").collect();
    assert_eq!(crops.len(), 1);
    assert_eq!(crops[0].severity, "warn");
    assert!(crops[0].location.contains("ppt/slides/slide1.xml"), "{}", crops[0].location);
    assert!(crops[0].detail.contains("ppt/media/image1.png"), "{}", crops[0].detail);
    assert!(crops[0].detail.contains("l=10000"), "{}", crops[0].detail);
    assert!(findings.iter().any(|f| f.id == "media/metadata" && f.location == "ppt/media/image1.png"));
}

#[test]
fn uncropped_image_is_clean() {
    // No srcRect, an all-zero srcRect, outward (negative) offsets, or a
    // percentage-formatted zero: nothing hidden, no crop finding.
    // (NaN/inf edges still report — see the case below.)
    for blip_fill in [
        r#"<p:blipFill><a:blip r:embed="rId2"/></p:blipFill>"#.to_string(),
        r#"<p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="0" t="0" r="0" b="0"/></p:blipFill>"#.to_string(),
        r#"<p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="-5000" t="0" r="0" b="-2000"/></p:blipFill>"#.to_string(),
        r#"<p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="0%" t="0%" r="0%" b="0%"/></p:blipFill>"#.to_string(),
    ] {
        let pic = format!(r#"<p:pic xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}">{blip_fill}</p:pic>"#);
        let bytes = package(&[
            ("[Content_Types].xml", &content_types()),
            ("_rels/.rels", &root_rels()),
            ("ppt/presentation.xml", &presentation()),
            (
                "ppt/_rels/presentation.xml.rels",
                &pres_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
                ),
            ),
            ("ppt/slides/slide1.xml", &slide(&pic)),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                &slide_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#,
                ),
            ),
            ("ppt/media/image1.png", b"fake-png-bytes"),
        ]);
        // The media part itself is reported (info), but no crop finding.
        let findings = findings_of(&bytes);
        assert!(findings.iter().all(|f| f.id != "image/crop-retains-data"), "{blip_fill}");
    }
}

#[test]
fn comment_authors_found() {
    let authors = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmAuthorLst xmlns:p="{P}"><p:cmAuthor id="0" name="Quill Ramsey" initials="QR" lastIdx="1" clrIdx="0"/><p:cmAuthor id="1" name="Ona Vettel" initials="OV" lastIdx="1" clrIdx="1"/></p:cmAuthorLst>"#
    );
    let comments = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmLst xmlns:p="{P}"><p:cm authorId="0" dt="2026-03-01T10:00:00Z" idx="1"><p:pos x="0" y="0"/><p:txBody><a:t xmlns:a="{A}">Check this.</a:t></p:txBody></p:cm><p:cm authorId="1" dt="2026-03-02T10:00:00Z" idx="2"><p:pos x="0" y="0"/><p:txBody><a:t xmlns:a="{A}">Agreed.</a:t></p:txBody></p:cm></p:cmLst>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/commentAuthors.xml", &authors.into_bytes()),
        ("ppt/comments/comment1.xml", &comments.into_bytes()),
    ]);
    let findings = findings_of(&bytes);
    // The comments part is not referenced by any rels here, so it is also an
    // orphan; the authors part likewise. Filter to the comment findings.
    let comment_findings: Vec<_> = findings.iter().filter(|f| f.id == "author-pii/comment").collect();
    assert_eq!(comment_findings.len(), 2);
    assert!(comment_findings.iter().all(|f| f.severity == "warn"));
    assert!(comment_findings.iter().any(|f| f.detail.contains("Quill Ramsey") && f.detail.contains("QR")));
    assert!(comment_findings.iter().any(|f| f.detail.contains("Ona Vettel")));
}

#[test]
fn core_properties_found() {
    let core = br#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Quill Ramsey</dc:creator><cp:lastModifiedBy>Ona Vettel</cp:lastModifiedBy></cp:coreProperties>"#;
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{OFFICE_DOC}" Target="ppt/presentation.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#
    );
    let ct = content_types();
    let rr = rels.into_bytes();
    let pres = presentation();
    let pr = pres_rels(
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
    );
    let s1 = plain_slide();
    let sr = slide_rels("");
    let core = core.to_vec();
    let bytes = package(&[
        ("[Content_Types].xml", ct.as_slice()),
        ("_rels/.rels", rr.as_slice()),
        ("ppt/presentation.xml", pres.as_slice()),
        ("ppt/_rels/presentation.xml.rels", pr.as_slice()),
        ("ppt/slides/slide1.xml", s1.as_slice()),
        ("ppt/slides/_rels/slide1.xml.rels", sr.as_slice()),
        ("docProps/core.xml", core.as_slice()),
    ]);
    let findings = findings_of(&bytes);
    assert!(findings.iter().any(|f| f.id == "author-pii/core-properties" && f.detail == "Quill Ramsey"));
    assert!(findings.iter().any(|f| f.id == "author-pii/core-properties" && f.detail == "Ona Vettel"));
}

#[test]
fn extended_properties_are_info() {
    let app = br#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>Quillworks Inc</Company></Properties>"#;
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{OFFICE_DOC}" Target="ppt/presentation.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/package/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#
    );
    let ct = content_types();
    let rr = rels.into_bytes();
    let pres = presentation();
    let pr = pres_rels(
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
    );
    let s1 = plain_slide();
    let sr = slide_rels("");
    let app = app.to_vec();
    let bytes = package(&[
        ("[Content_Types].xml", ct.as_slice()),
        ("_rels/.rels", rr.as_slice()),
        ("ppt/presentation.xml", pres.as_slice()),
        ("ppt/_rels/presentation.xml.rels", pr.as_slice()),
        ("ppt/slides/slide1.xml", s1.as_slice()),
        ("ppt/slides/_rels/slide1.xml.rels", sr.as_slice()),
        ("docProps/app.xml", app.as_slice()),
    ]);
    let findings = findings_of(&bytes);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].id, "author-pii/extended-properties");
    assert_eq!(findings[0].severity, "info");
    assert_eq!(findings[0].detail, "Quillworks Inc");
}

#[test]
fn media_parts_found() {
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            &slide_rels(concat!(
                r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/video" Target="../media/movie.mp4"/>"#,
                r#"<Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio" Target="../media/narration.mp3"/>"#,
            )),
        ),
        ("ppt/media/movie.mp4", b"fake-mp4-bytes"),
        ("ppt/media/narration.mp3", b"fake-mp3-bytes"),
    ]);
    let findings = findings_of(&bytes);
    let media: Vec<_> = findings.iter().filter(|f| f.id == "media/metadata").collect();
    assert_eq!(media.len(), 2);
    assert!(media.iter().all(|f| f.severity == "info"));
    assert!(media.iter().any(|f| f.location == "ppt/media/movie.mp4" && f.detail.contains("video")));
    assert!(media.iter().any(|f| f.location == "ppt/media/narration.mp3" && f.detail.contains("audio")));
}

#[test]
fn vba_and_ole_found_by_relationship_type() {
    // Reachable active content at non-standard paths: caught by relationship
    // type, and reachable means neither is an orphan.
    let rels = pres_rels(concat!(
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
        r#"<Relationship Id="rId7" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="custom/macros.bin"/>"#,
        r#"<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="custom/object.bin"/>"#,
    ));
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        ("ppt/_rels/presentation.xml.rels", &rels),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/custom/macros.bin", b"fake-macro-bytes"),
        ("ppt/custom/object.bin", b"fake-ole-bytes"),
    ]);
    let findings = findings_of(&bytes);
    assert!(findings.iter().any(|f| f.id == "active-content/vba" && f.location == "ppt/custom/macros.bin"));
    assert!(findings.iter().any(|f| f.id == "active-content/ole" && f.location == "ppt/custom/object.bin"));
    assert!(findings.iter().all(|f| f.id != "package/orphan-part"));
}

#[test]
fn ole_fallback_by_directory() {
    // An embedding with no relationship at all: the `ppt/embeddings/`
    // fallback still reports it (and it is an orphan too).
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/embeddings/oleObject1.bin", b"fake-ole-bytes"),
    ]);
    let findings = findings_of(&bytes);
    assert!(findings.iter().any(|f| f.id == "active-content/ole" && f.location == "ppt/embeddings/oleObject1.bin"));
}

#[test]
fn orphan_part_found() {
    // ppt/slides/slide9.xml is not referenced by any relationship.
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/slides/slide9.xml", &plain_slide()),
    ]);
    let findings = findings_of(&bytes);
    // slide9.xml and its (nonexistent) rels: only slide9.xml is the orphan;
    // its rels path was never created so nothing references it either way.
    let orphans: Vec<_> = findings.iter().filter(|f| f.id == "package/orphan-part").collect();
    assert_eq!(orphans.len(), 1);
    assert_eq!(orphans[0].location, "ppt/slides/slide9.xml");
    assert_eq!(orphans[0].severity, "info");
}

#[test]
fn orphan_subtree_rels_do_not_rescue_parts() {
    // Reachability is traversed from the package root: `ppt/secret.xml` is
    // orphaned, so its own `.rels` file must not rescue `ppt/hidden.xml`.
    let secret_rels = pres_rels(
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="hidden.xml"/>"#,
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("ppt/secret.xml", br#"<?xml version="1.0"?><secret/>"#),
        ("ppt/_rels/secret.xml.rels", &secret_rels),
        ("ppt/hidden.xml", br#"<?xml version="1.0"?><hidden/>"#),
    ]);
    let findings = findings_of(&bytes);
    let orphans: Vec<&str> = findings.iter().filter(|f| f.id == "package/orphan-part").map(|f| f.location.as_str()).collect();
    assert_eq!(findings.len(), orphans.len());
    assert!(orphans.contains(&"ppt/secret.xml"));
    assert!(orphans.contains(&"ppt/_rels/secret.xml.rels"));
    assert!(orphans.contains(&"ppt/hidden.xml"));
}

#[test]
fn external_relationship_targets_are_not_orphans() {
    let rels = pres_rels(&format!(
        "{}{}",
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
        r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/report" TargetMode="External"/>"#,
    ));
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        ("ppt/_rels/presentation.xml.rels", &rels),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    assert!(findings_of(&bytes).is_empty());
}

#[test]
fn clean_file_has_no_findings() {
    assert!(findings_of(&clean_package()).is_empty());
}

#[test]
fn unusual_prefixes_still_detected() {
    // Matching is by namespace URI, not prefix.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p1:sld xmlns:p1="{P}" show="0"><p1:cSld><p1:spTree/></p1:cSld></p1:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &hidden.into_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].id, "hidden/slide");
}

#[test]
fn missing_presentation_xml_is_an_error() {
    let bytes = package(&[("[Content_Types].xml", &content_types()), ("_rels/.rels", &root_rels())]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Xml(p, _)) if p == "ppt/presentation.xml"));
}

#[test]
fn malformed_zip_is_an_error_not_a_panic() {
    assert!(matches!(audit_bytes(b"not a zip at all"), Err(AuditError::Zip(_))));
}

#[test]
fn truncated_xml_is_an_error_not_a_silent_pass() {
    // Cut mid-tag: quick-xml reports the truncation; the audit must not
    // silently pass a half-read part.
    let mut doc = presentation();
    doc.truncate(doc.len() / 2);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &doc),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Xml(_, _))));
}

#[test]
fn mismatched_end_tag_is_an_error() {
    let bad = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="{P}"><p:sldIdLst></p:WRONG></p:sldIdLst></p:presentation>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &bad.into_bytes()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Xml(_, _))));
}

#[test]
fn multiple_root_elements_is_an_error() {
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="{P}"><p:sldIdLst/></p:presentation><p:presentation xmlns:p="{P}"/>"#
    );
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &doc.into_bytes()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Xml(_, _))));
}

#[test]
fn findings_serialize_to_json() {
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="false"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &hidden.into_bytes()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    let json = serde_json::to_value(&findings).unwrap();
    let first = &json[0];
    assert_eq!(first["id"], serde_json::json!("hidden/slide"));
    assert_eq!(first["severity"], serde_json::json!("warn"));
    assert!(first["location"].as_str().unwrap().contains("ppt/slides/slide1.xml"));
    // Deterministic order: re-running gives the same sequence.
    assert_eq!(ids_of(&bytes), ids_of(&bytes));
}

#[test]
fn nonfinite_crop_edge_is_reported() {
    // NaN/inf edges are invalid values: fail closed, report the crop.
    for edge in ["NaN", "inf", "-inf"] {
        let blip_fill = format!(r#"<p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="{edge}" t="0" r="0" b="0"/></p:blipFill>"#);
        let pic = format!(r#"<p:pic xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}">{blip_fill}</p:pic>"#);
        let bytes = package(&[
            ("[Content_Types].xml", &content_types()),
            ("_rels/.rels", &root_rels()),
            ("ppt/presentation.xml", &presentation()),
            (
                "ppt/_rels/presentation.xml.rels",
                &pres_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
                ),
            ),
            ("ppt/slides/slide1.xml", &slide(&pic)),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                &slide_rels(
                    r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>"#,
                ),
            ),
            ("ppt/media/image1.png", b"fake-png-bytes"),
        ]);
        let findings = findings_of(&bytes);
        assert!(findings.iter().any(|f| f.id == "image/crop-retains-data"), "{edge}");
    }
}

#[test]
fn case_variant_package_is_scanned_not_skipped() {
    // OPC part names are case-insensitive: the same package spelled in
    // uppercase must produce the same findings, reported with the file's
    // own spelling, and no false orphans.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_RELS/.RELS", &root_rels()),
        ("PPT/PRESENTATION.XML", &presentation()),
        (
            "PPT/_RELS/PRESENTATION.XML.RELS",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("PPT/SLIDES/SLIDE1.XML", &hidden.into_bytes()),
        ("PPT/SLIDES/_RELS/SLIDE1.XML.RELS", &slide_rels("")),
    ]);
    let findings = findings_of(&bytes);
    assert_eq!(ids_of(&bytes), vec!["hidden/slide".to_string()], "{findings:?}");
    assert!(findings[0].location.contains("PPT/SLIDES/SLIDE1.XML"), "{}", findings[0].location);
}

#[test]
fn case_variant_properties_comments_notes_media_and_vba_found() {
    let authors = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmAuthorLst xmlns:p="{P}"><p:cmAuthor id="0" name="Quill Ramsey" initials="QR" lastIdx="1" clrIdx="0"/></p:cmAuthorLst>"#
    );
    let comments = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><p:cmLst xmlns:p="{P}"><p:cm authorId="0" dt="2026-03-01T10:00:00Z" idx="1"><p:pos x="0" y="0"/><p:txBody><a:t xmlns:a="{A}">Check this.</a:t></p:txBody></p:cm></p:cmLst>"#
    );
    let core = br#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Quill Ramsey</dc:creator></cp:coreProperties>"#;
    let app = br#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>Quillworks Inc</Company></Properties>"#;
    let notes = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:notes xmlns:p="{P}"><p:cSld><p:spTree/></p:cSld></p:notes>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("ppt/slides/_rels/slide1.xml.rels", &slide_rels("")),
        ("PPT/COMMENTAUTHORS.XML", &authors.into_bytes()),
        ("PPT/COMMENTS/COMMENT1.XML", &comments.into_bytes()),
        ("docProps/Core.XML", core),
        ("DOCPROPS/APP.XML", app),
        ("PPT/NOTESSLIDES/NOTES1.XML", &notes.into_bytes()),
        ("PPT/MEDIA/CLIP.MP4", b"fake-video-bytes"),
        ("PPT/VBAPROJECT.BIN", b"fake-vba-bytes"),
        ("PPT/EMBEDDINGS/OLE1.BIN", b"fake-ole-bytes"),
    ]);
    let ids = ids_of(&bytes);
    for expected in [
        "author-pii/comment",
        "author-pii/core-properties",
        "author-pii/extended-properties",
        "notes/slide",
        "media/metadata",
        "active-content/vba",
        "active-content/ole",
    ] {
        assert!(ids.iter().any(|id| id == expected), "missing {expected}: {ids:?}");
    }
    let findings = findings_of(&bytes);
    assert!(findings.iter().any(|f| f.id == "author-pii/core-properties" && f.location.starts_with("docProps/Core.XML")), "{findings:?}");
}

#[test]
fn case_variant_duplicate_names_are_rejected() {
    // Two entries differing only by case name the same OPC part; which copy
    // a recipient's reader opens is ambiguous, so the audit fails closed.
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
            ),
        ),
        ("ppt/slides/slide1.xml", &plain_slide()),
        ("PPT/SLIDES/SLIDE1.XML", &plain_slide()),
    ]);
    assert!(matches!(audit_bytes(&bytes), Err(AuditError::Limit(_))));
}

#[test]
fn percent_encoded_slide_target_is_scanned() {
    // Relationship targets are URIs: `slide%201.xml` names the part
    // `custom/slide 1.xml`, outside the conventional directory.
    let hidden = format!(r#"<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="{P}" show="0"><p:cSld><p:spTree/></p:cSld></p:sld>"#);
    let bytes = package(&[
        ("[Content_Types].xml", &content_types()),
        ("_rels/.rels", &root_rels()),
        ("ppt/presentation.xml", &presentation()),
        (
            "ppt/_rels/presentation.xml.rels",
            &pres_rels(
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../custom/slide%201.xml"/>"#,
            ),
        ),
        ("custom/slide 1.xml", &hidden.into_bytes()),
    ]);
    let findings = findings_of(&bytes);
    assert_eq!(ids_of(&bytes), vec!["hidden/slide".to_string()], "{findings:?}");
    assert!(findings[0].location.contains("custom/slide 1.xml"), "{}", findings[0].location);
}
