//! Promote the SVG relationship of an OOXML blip that has no raster fallback. The pinned
//! DrawingML reader needs a primary relationship even when the blip supplies an SVG extension.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;

use craft_xml::{Canonical, Event, Options, esc_attr};

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const SVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const SVG_EXT: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";

struct Blip {
    depth: usize,
    insert_at: usize,
    prefix: String,
    extensions: bool,
    svg_extension: bool,
}

fn promote(bytes: &[u8]) -> Option<Vec<u8>> {
    // Most parts have no SVG extension. Avoid parsing or allocating for them.
    if !bytes.windows(b"svgBlip".len()).any(|w| w == b"svgBlip") {
        return None;
    }
    let xml = std::str::from_utf8(bytes).ok()?;
    let names = Canonical::new(&[
        ("a", DRAWING),
        ("a", "http://purl.oclc.org/ooxml/drawingml/main"),
        ("r", REL),
        ("r", "http://purl.oclc.org/ooxml/officeDocument/relationships"),
        ("svg", SVG),
    ]);
    let options = Options { ns_decls: true, strict_end_tags: true, ..Options::canonical(&names) };
    let mut events = options.events(bytes);
    let (mut depth, mut copied) = (0, 0);
    let mut blip: Option<Blip> = None;
    let mut out = String::new();
    while let Some(event) = events.next().ok()? {
        match event {
            Event::Start { name, attrs } => {
                depth += 1;
                let attr = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
                if let Some(b) = &mut blip {
                    match depth - b.depth {
                        1 => b.extensions = name == "a:extLst",
                        2 => b.svg_extension = b.extensions && name == "a:ext" && attr("uri") == Some(SVG_EXT),
                        3 if b.svg_extension && name == "svg:svgBlip" => {
                            let relationship = |key| attr(key).filter(|v| !v.is_empty());
                            if let Some((kind, id)) =
                                relationship("r:embed").map(|id| ("embed", id)).or_else(|| relationship("r:link").map(|id| ("link", id)))
                            {
                                out.push_str(xml.get(copied..b.insert_at)?);
                                let p = &b.prefix;
                                write!(&mut out, " xmlns:{p}=\"{REL}\" {p}:{kind}=\"{}\"", esc_attr(id)).ok()?;
                                copied = b.insert_at;
                                blip = None;
                            }
                        }
                        _ => {}
                    }
                } else if name == "a:blip" && attr("r:embed").is_none() && attr("r:link").is_none() {
                    // The SVG's prefix can be declared on the child itself. Give the new
                    // attribute its own binding without changing the scope of existing prefixes.
                    let mut prefix = "dcSvg".to_string();
                    while attrs.iter().any(|(key, _)| key.strip_prefix("xmlns:") == Some(prefix.as_str())) {
                        prefix.push('_');
                    }
                    blip = Some(Blip { depth, insert_at: events.span().end.checked_sub(1)?, prefix, extensions: false, svg_extension: false });
                }
            }
            Event::End { .. } => {
                if blip.as_ref().is_some_and(|b| b.depth == depth) {
                    blip = None;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(xml.get(copied..)?);
    Some(out.into_bytes())
}

pub(super) fn normalize(bytes: &[u8]) -> Cow<'_, [u8]> {
    rewrite_package(bytes).map_or(Cow::Borrowed(bytes), Cow::Owned)
}

fn rewrite_package(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut lazy = craft_opc::LazyPackage::open(bytes, &craft_pptx::LIMITS).ok()?;
    let names: Vec<String> = lazy
        .names()
        .into_iter()
        .filter(|name| name.ends_with(".xml") && !name.starts_with("docprops/") && *name != "[content_types].xml")
        .map(str::to_owned)
        .collect();
    let mut rewritten = HashMap::new();
    for name in names {
        if let Ok(Some(data)) = lazy.read_optional_limited(&name, craft_pptx::MAX_XML_PART as u64)
            && let Some(xml) = promote(&data)
            && let Some(stored) = lazy.canonical(&name)
        {
            rewritten.insert(name, (stored, xml));
        }
    }
    if rewritten.is_empty() {
        return None;
    }
    // Exceptional path only: repackage corrected XML. Don't make a copy of every media part.
    let pkg = craft_opc::Package::open(bytes, &craft_pptx::LIMITS).ok()?;
    let mut zip = craft_opc::ZipOut::new();
    for name in pkg.names() {
        let original = pkg.get(name)?;
        let corrected = rewritten.remove(&craft_opc::normalize(name)).and_then(|(stored, xml)| {
            // The eager reader may pick another case-variant entry because the deck's
            // relationships name it. Never substitute bytes from the unreferenced part.
            if stored.trim_start_matches('/') == name { Some(xml) } else { promote(original) }
        });
        let data = corrected.as_deref().unwrap_or(original);
        zip.add(name, data, craft_opc::compression_for(name)).ok()?;
    }
    zip.finish().ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::sync::Arc;

    use deckcraft_model::style::PictureFill;
    use deckcraft_model::{Shape, ShapeId, ShapeKind, Xfrm, defaults};

    use super::{DRAWING, REL, SVG, SVG_EXT, promote};

    #[test]
    fn imports_svg_only_picture_despite_damaged_xml_and_case_variants() {
        let mut deck = defaults::new_presentation(None);
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#;
        let media = deck.add_media("picture.svg", "image/svg+xml", svg.to_vec()).expect("SVG media");
        Arc::make_mut(&mut deck.slides[0]).shapes.push(Shape {
            id: ShapeId(300),
            xfrm: Some(Xfrm::new(10.0, 20.0, 50.0, 25.0)),
            kind: ShapeKind::Picture { fill: PictureFill { media, ..Default::default() } },
            ..Default::default()
        });
        let baseline = crate::export(&deck).expect("export");
        let pkg = craft_opc::Package::open(&baseline, &craft_pptx::LIMITS).expect("open ZIP");
        let mut out = craft_opc::ZipOut::new();
        let damaged = b"<unreferencedCustomXml>unique payload</unreferencedCustomXml>";
        out.add("customXml/item1.xml", damaged, craft_opc::Compression::Store).expect("optional part");
        for name in pkg.names() {
            let data = pkg.get(name).expect("part");
            let fixture;
            let data = if name == "ppt/slides/slide1.xml" {
                let xml = std::str::from_utf8(data).expect("slide XML");
                let (first, rest) = xml.split_once("<a:blip r:embed=\"").expect("primary blip");
                let (id, rest) = rest.split_once('"').expect("relationship value");
                let tail = rest.strip_prefix("/>").expect("empty primary blip");
                fixture = format!(
                    r#"{first}<a:blip cstate="print"><a:extLst><a:ext uri="{SVG_EXT}"><s:svgBlip xmlns:s="{SVG}" xmlns:rel="{REL}" rel:embed='{id}'/></a:ext></a:extLst></a:blip>{tail}"#
                );
                // The ZIP probe sees this spelling first. The slide relationship names the
                // lower-case spelling, so its real relationship ID must win on import.
                let decoy = fixture.replace(&format!("rel:embed='{id}'"), "rel:embed='rId999'");
                out.add("ppt/slides/SLIDE1.XML", decoy.as_bytes(), craft_opc::Compression::Deflate).expect("case-variant part");
                fixture.as_bytes()
            } else {
                data
            };
            out.add(name, data, craft_opc::compression_for(name)).expect("add part");
        }
        let mut fixture = out.finish().expect("finish ZIP");
        let payload = fixture.windows(damaged.len()).position(|w| w == damaged).expect("stored payload");
        fixture[payload] ^= 1; // Break the optional part's checksum, not the ZIP directory.
        let imported = crate::import(&fixture).expect("import SVG-only picture");
        let fill = imported.slides[0]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Picture { fill } => Some(fill),
                _ => None,
            })
            .expect("imported picture");
        assert_eq!(imported.media(fill.media).expect("imported SVG").data.as_slice(), svg);
    }

    #[test]
    fn keeps_raster_fallback_and_ignores_svg_in_an_unrelated_extension() {
        let xml = format!(
            r#"<root xmlns:a="{DRAWING}" xmlns:r="{REL}" xmlns:s="{SVG}">
                <a:blip r:embed="rId1"><a:extLst><a:ext uri="{SVG_EXT}"><s:svgBlip r:embed="rId2"/></a:ext></a:extLst></a:blip>
                <a:blip><a:extLst><a:ext uri="unrelated"><s:svgBlip r:embed="rId3"/></a:ext></a:extLst></a:blip>
                <a:blip><!-- <s:svgBlip r:embed="rId4"/> --></a:blip>
            </root>"#
        );
        assert_eq!(promote(xml.as_bytes()), None);
    }
}
